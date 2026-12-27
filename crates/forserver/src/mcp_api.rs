//! M12: MCP API routes under `/api/mcp/*` plus the runtime `active.json`
//! lifecycle used by `forlite-mcp`.
//!
//! All endpoints are read-only on evidence. `add_tag` / `add_note` reuse the
//! existing `/api/tags` and `/api/notes` endpoints. Errors always use the
//! compact JSON envelope `{ "code": "...", "message": "..." }`.

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use forcore::db::{ContentHit, Db, NodeRec, SourceRec, VolumeRec, KIND_DIR, KIND_FILE, KIND_LINK};
use forcore::email;
use forcore::ops;
use forcore::overview;
use forcore::scan::{scan_view, ScanOpts};
use forcore::triage::{self, TriageReport};
use forcore::web;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{effective_rules, load_node, ActiveCase, App};
use crate::ApiErr;

const DEFAULT_LIMIT: usize = 25;
const MAX_LIMIT: usize = 100;
const GREP_TIMEOUT_SECS: u64 = 30;
const MAX_GREP_PATTERNS: usize = 16;
const MAX_PATTERN_BYTES: usize = 128;
const MAX_GREP_CONTEXT: usize = 64;
const MAX_READ_WINDOW: u64 = 8 * 1024 * 1024;

// ---------------- error envelope ----------------

pub(crate) struct McpErr {
    code: &'static str,
    message: String,
}

impl McpErr {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self::new("NOT_FOUND", message)
    }
    fn from_anyhow(e: anyhow::Error) -> Self {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("not found") {
            Self::not_found(msg)
        } else {
            Self::new("BACKEND_ERROR", msg)
        }
    }
}

impl IntoResponse for McpErr {
    fn into_response(self) -> Response {
        let status = match self.code {
            "UNAUTHENTICATED" => StatusCode::UNAUTHORIZED,
            "INVALID_ARGUMENT" => StatusCode::BAD_REQUEST,
            "NOT_FOUND" => StatusCode::NOT_FOUND,
            "NO_ACTIVE_CASE" | "STALE_STATE" | "NO_TRIAGE" => StatusCode::CONFLICT,
            "TIMEOUT" => StatusCode::GATEWAY_TIMEOUT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (
            status,
            Json(json!({ "code": self.code, "message": self.message })),
        )
            .into_response()
    }
}

pub(crate) fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "code": "UNAUTHENTICATED", "message": "invalid token" })),
    )
        .into_response()
}

async fn run_mcp<T, F>(st: &App, f: F) -> Result<T, McpErr>
where
    T: Send + 'static,
    F: FnOnce(&mut ActiveCase) -> Result<T, McpErr> + Send + 'static,
{
    let active = st.active.clone();
    match tokio::task::spawn_blocking(move || {
        let mut guard = active.lock().unwrap();
        let case = guard
            .as_mut()
            .ok_or_else(|| McpErr::new("NO_ACTIVE_CASE", "no case is open"))?;
        f(case)
    })
    .await
    {
        Ok(r) => r,
        Err(e) => Err(McpErr::new("BACKEND_ERROR", format!("task failed: {e}"))),
    }
}

// ---------------- active.json runtime state ----------------

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn case_id_string(id: Option<&str>, case_path: &Path) -> String {
    id.map(|s| s.to_string()).unwrap_or_else(|| {
        case_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("case")
            .to_string()
    })
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

/// Atomic write of `active.json` (schema_version 1). Directory 0700, file
/// 0600. Never logs the token. Preserves `opened_at` when the same case is
/// written again.
pub(crate) fn write_active_state(
    state_file: &Path,
    port: u16,
    token: &str,
    case_id: &str,
    case_path: &Path,
) -> anyhow::Result<()> {
    let dir = state_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let _ = set_mode(dir, 0o700);

    let abs = forcore::paths::clean_canonical(std::fs::canonicalize(case_path).unwrap_or_else(|_| {
        if case_path.is_absolute() {
            case_path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|c| c.join(case_path))
                .unwrap_or_else(|_| case_path.to_path_buf())
        }
    }));
    let abs_str = abs.to_string_lossy().to_string();
    let opened_at = std::fs::read_to_string(state_file)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| {
            v.get("case_path").and_then(Value::as_str) == Some(abs_str.as_str())
                && v.get("case_id").and_then(Value::as_str) == Some(case_id)
        })
        .and_then(|v| v.get("opened_at").and_then(Value::as_i64))
        .unwrap_or_else(now_secs);
    let now = now_secs();
    let obj = json!({
        "schema_version": 1,
        "port": port,
        "token": token,
        "pid": std::process::id(),
        "case_id": case_id,
        "case_path": abs_str,
        "opened_at": opened_at,
        "updated_at": now,
    });
    let fname = state_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("active.json");
    let tmp = dir.join(format!(".{fname}.tmp.{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(&obj)?.as_bytes())?;
        f.sync_all()?;
    }
    let _ = set_mode(&tmp, 0o600);
    std::fs::rename(&tmp, state_file)?;
    let _ = set_mode(state_file, 0o600);
    Ok(())
}

/// Remove `active.json` only when pid + port + token still match this process.
pub(crate) fn remove_active_state_if_owner(
    state_file: &Path,
    pid: u32,
    port: u16,
    token: &str,
) {
    let Ok(raw) = std::fs::read_to_string(state_file) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let same = v.get("pid").and_then(Value::as_u64) == Some(pid as u64)
        && v.get("port").and_then(Value::as_u64) == Some(port as u64)
        && v.get("token").and_then(Value::as_str) == Some(token);
    if same {
        let _ = std::fs::remove_file(state_file);
    }
}

// ---------------- helpers ----------------

fn kind_str(kind: u8) -> &'static str {
    match kind {
        KIND_FILE => "file",
        KIND_DIR => "dir",
        KIND_LINK => "link",
        _ => "other",
    }
}

fn clamp_limit(raw: Option<usize>, default: usize, max: usize) -> usize {
    raw.unwrap_or(default).clamp(1, max)
}

fn encode_cursor(offset: usize) -> String {
    let raw = json!({ "v": 1, "o": offset }).to_string();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

fn decode_cursor(raw: Option<&str>) -> Result<usize, McpErr> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|_| McpErr::invalid("invalid cursor"))?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| McpErr::invalid("invalid cursor"))?;
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(McpErr::invalid("invalid cursor version"));
    }
    let o = v
        .get("o")
        .and_then(Value::as_u64)
        .ok_or_else(|| McpErr::invalid("invalid cursor offset"))?;
    usize::try_from(o).map_err(|_| McpErr::invalid("invalid cursor offset"))
}

fn envelope(items: Vec<Value>, offset: usize, limit: usize, more: bool) -> Value {
    let mut m = Map::new();
    let returned = items.len();
    m.insert("items".into(), Value::Array(items));
    m.insert("returned".into(), json!(returned));
    m.insert("truncated".into(), json!(more));
    if more {
        m.insert("next_cursor".into(), json!(encode_cursor(offset + limit)));
    }
    Value::Object(m)
}

fn page_vec(all: Vec<Value>, offset: usize, limit: usize) -> Value {
    let more = all.len() > offset + limit;
    let items: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
    envelope(items, offset, limit, more)
}

fn norm_path(p: Option<&str>) -> String {
    let mut s = p.unwrap_or("/").trim().to_string();
    if s.is_empty() {
        s = "/".to_string();
    }
    if !s.starts_with('/') {
        s.insert(0, '/');
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

fn validate_source(db: &Db, source_id: Option<i64>) -> Result<Option<i64>, McpErr> {
    if let Some(sid) = source_id {
        if db.source_by_id(sid).map_err(McpErr::from_anyhow)?.is_none() {
            return Err(McpErr::not_found(format!("source #{sid} not found")));
        }
    }
    Ok(source_id)
}

fn validate_volume(db: &Db, volume_id: Option<i64>) -> Result<Option<i64>, McpErr> {
    if let Some(vid) = volume_id {
        if db.volume_by_id(vid).map_err(McpErr::from_anyhow)?.is_none() {
            return Err(McpErr::not_found(format!("volume #{vid} not found")));
        }
    }
    Ok(volume_id)
}

fn truncate_bytes_str(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

fn q_matches(needle: &str, parts: &[&str]) -> bool {
    if needle.is_empty() {
        return true;
    }
    parts.iter().any(|p| p.to_ascii_lowercase().contains(needle))
}

// ---------------- case_state ----------------

fn build_state_json(case: &ActiveCase) -> Result<Value, McpErr> {
    let d = &case.db;
    let mut sources = Vec::new();
    let mut counts = (0i64, 0i64, 0i64, 0i64); // nodes, files, dirs, deleted
    let mut volume_count = 0usize;
    let mut indexing = false;
    for s in d.sources().map_err(McpErr::from_anyhow)? {
        if s.state == "queued" || s.state == "indexing" {
            indexing = true;
        }
        let mut vols = Vec::new();
        for vol in d.volumes(s.id).map_err(McpErr::from_anyhow)? {
            let st = d.stats(vol.id).map_err(McpErr::from_anyhow)?;
            counts.0 += st.total;
            counts.1 += st.files;
            counts.2 += st.dirs;
            counts.3 += st.deleted;
            volume_count += 1;
            let mut vm = Map::new();
            vm.insert("id".into(), json!(vol.id));
            vm.insert("idx".into(), json!(vol.idx));
            if let Some(l) = &vol.label {
                if !l.is_empty() {
                    vm.insert("label".into(), json!(l));
                }
            }
            if let Some(n) = &vol.name {
                if !n.is_empty() {
                    vm.insert("name".into(), json!(n));
                }
            }
            vm.insert("fs_type".into(), json!(vol.fs_type));
            vm.insert("locked".into(), json!(vol.fs_type == "luks"));
            vm.insert("files".into(), json!(st.files));
            vm.insert("dirs".into(), json!(st.dirs));
            vm.insert("deleted".into(), json!(st.deleted));
            vols.push(Value::Object(vm));
        }
        let mut sm = Map::new();
        sm.insert("id".into(), json!(s.id));
        sm.insert("path".into(), json!(s.path));
        sm.insert("format".into(), json!(s.format));
        sm.insert("state".into(), json!(s.state));
        if let Some(e) = &s.error {
            if !e.is_empty() {
                sm.insert("error".into(), json!(e));
            }
        }
        sm.insert("volumes".into(), Value::Array(vols));
        sources.push(Value::Object(sm));
    }
    let mut out = Map::new();
    out.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
    out.insert(
        "schema_version".into(),
        json!(forcore::db::SCHEMA_VERSION),
    );
    out.insert(
        "case_id".into(),
        json!(case_id_string(case.id.as_deref(), &case.path)),
    );
    out.insert("case_title".into(), json!(case.title));
    out.insert(
        "case_path".into(),
        json!(std::fs::canonicalize(&case.path)
            .unwrap_or_else(|_| case.path.clone())
            .to_string_lossy()),
    );
    out.insert("indexing".into(), json!(indexing));
    out.insert(
        "counts".into(),
        json!({
            "sources": sources.len(),
            "volumes": volume_count,
            "nodes": counts.0,
            "files": counts.1,
            "dirs": counts.2,
            "deleted": counts.3,
        }),
    );
    out.insert("sources".into(), Value::Array(sources));
    if let Some(tr) = &case.last_triage {
        out.insert("triage_at".into(), json!(tr.generated_at));
    }
    Ok(Value::Object(out))
}

pub(crate) async fn api_mcp_state(State(st): State<App>) -> Result<Json<Value>, McpErr> {
    let v = run_mcp(&st, |case| build_state_json(case)).await?;
    Ok(Json(v))
}

// ---------------- get_overview ----------------

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    source_id: Option<i64>,
}

fn compact_file_row(f: &overview::FileRow) -> Value {
    json!({
        "node_id": f.node_id,
        "volume_id": f.volume_id,
        "source_id": f.source_id,
        "path": f.path,
        "name": f.name,
        "size": f.size,
        "mtime": f.mtime,
        "deleted": f.deleted,
    })
}

pub(crate) async fn api_mcp_overview(
    State(st): State<App>,
    Query(q): Query<OverviewQuery>,
) -> Result<Json<Value>, McpErr> {
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, q.source_id)?;
        let ov = overview::build_for_source(&case.db, case.last_triage.as_ref(), source_id)
            .map_err(McpErr::from_anyhow)?;
        let mut out = Map::new();
        if let Some(sid) = source_id {
            out.insert("source_id".into(), json!(sid));
        }
        out.insert(
            "totals".into(),
            json!({
                "sources": ov.sources,
                "volumes": ov.volumes,
                "entries": ov.entries,
                "files": ov.files,
                "dirs": ov.dirs,
                "deleted": ov.deleted,
                "bytes": ov.bytes,
                "locked_volumes": ov.locked_volumes,
                "tag_count": ov.tag_count,
                "note_count": ov.note_count,
                "indexing": ov.indexing,
            }),
        );
        out.insert(
            "timeline".into(),
            json!({
                "min": ov.timeline_min,
                "max": ov.timeline_max,
                "dated_files": ov.dated_files,
                "buckets": ov.histogram.iter().take(72).collect::<Vec<_>>(),
            }),
        );
        out.insert(
            "extensions".into(),
            json!(ov.extensions.iter().take(8).collect::<Vec<_>>()),
        );
        out.insert("sizes".into(), json!(ov.sizes));
        let per_vol: Vec<Value> = ov
            .per_volume
            .iter()
            .map(|r| {
                json!({
                    "source_id": r.source_id,
                    "volume_id": r.volume_id,
                    "idx": r.idx,
                    "fs_type": r.fs_type,
                    "label": r.label,
                    "name": r.name,
                    "files": r.files,
                    "dirs": r.dirs,
                    "deleted": r.deleted,
                    "bytes": r.bytes,
                    "luks_locked": r.luks_locked,
                })
            })
            .collect();
        out.insert("per_volume".into(), Value::Array(per_vol));
        out.insert(
            "top_largest".into(),
            Value::Array(ov.top_largest.iter().take(5).map(compact_file_row).collect()),
        );
        out.insert(
            "recent".into(),
            Value::Array(ov.recent.iter().take(5).map(compact_file_row).collect()),
        );
        out.insert(
            "triage".into(),
            json!({
                "ran": ov.triage.ran,
                "flags": ov.triage.flags,
                "suspicious": ov.triage.suspicious,
                "deleted_files": ov.triage.deleted_files,
                "mismatch": ov.triage.mismatch,
                "encrypted": ov.triage.encrypted,
                "interesting": ov.triage.interesting,
                "notes": ov.triage.notes.iter().take(5).cloned().collect::<Vec<_>>(),
            }),
        );
        let locked: Vec<Value> = ov
            .locked
            .iter()
            .map(|r| {
                json!({
                    "source_id": r.source_id,
                    "volume_id": r.volume_id,
                    "idx": r.idx,
                    "fs_type": r.fs_type,
                    "label": r.label,
                    "name": r.name,
                })
            })
            .collect();
        out.insert("locked_volumes".into(), Value::Array(locked));
        Ok(Value::Object(out))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- list_tree ----------------

#[derive(Deserialize)]
pub(crate) struct TreeMcpQuery {
    volume_id: Option<i64>,
    path: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn api_mcp_tree(
    State(st): State<App>,
    Query(q): Query<TreeMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let vid = q
        .volume_id
        .ok_or_else(|| McpErr::invalid("volume_id is required"))?;
    let path = norm_path(q.path.as_deref());
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let v = run_mcp(&st, move |case| {
        if case.db.volume_by_id(vid).map_err(McpErr::from_anyhow)?.is_none() {
            return Err(McpErr::not_found(format!("volume #{vid} not found")));
        }
        if path != "/"
            && case
                .db
                .find_path(vid, &path)
                .map_err(McpErr::from_anyhow)?
                .is_none()
        {
            return Err(McpErr::not_found("path not found"));
        }
        let rows = case
            .db
            .list_dir_page(vid, &path, limit + 1, offset)
            .map_err(McpErr::from_anyhow)?;
        let more = rows.len() > limit;
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit)
            .map(|n| {
                json!({
                    "node_id": n.id,
                    "name": n.name,
                    "path": n.path,
                    "kind": kind_str(n.kind),
                    "size": n.size,
                    "mtime": n.mtime,
                    "deleted": n.deleted,
                })
            })
            .collect();
        Ok(envelope(items, offset, limit, more))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- search ----------------

#[derive(Deserialize)]
pub(crate) struct SearchMcpQuery {
    q: Option<String>,
    mode: Option<String>,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    limit: Option<usize>,
    cursor: Option<String>,
}

fn hit_json(h: &ContentHit, with_snippet: bool) -> Value {
    let mut m = Map::new();
    m.insert("node_id".into(), json!(h.node.id));
    m.insert("volume_id".into(), json!(h.volume_id));
    m.insert("source_id".into(), json!(h.source_id));
    m.insert("name".into(), json!(h.node.name));
    m.insert("path".into(), json!(h.node.path));
    m.insert("kind".into(), json!(kind_str(h.node.kind)));
    m.insert("size".into(), json!(h.node.size));
    m.insert("mtime".into(), json!(h.node.mtime));
    if h.node.deleted {
        m.insert("deleted".into(), json!(true));
    }
    if with_snippet {
        m.insert("snippet".into(), json!(h.snippet));
    }
    Value::Object(m)
}

pub(crate) async fn api_mcp_search(
    State(st): State<App>,
    Query(q): Query<SearchMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let needle = q
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpErr::invalid("q is required"))?
        .to_string();
    let mode = q.mode.unwrap_or_else(|| "all".to_string()).to_ascii_lowercase();
    let mode = match mode.as_str() {
        "all" => "all",
        "name" | "file" => "name",
        "content" => "content",
        _ => return Err(McpErr::invalid("mode must be all|name|content")),
    };
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let source_id = q.source_id;
    let volume_id = q.volume_id;
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        let volume_id = validate_volume(&case.db, volume_id)?;
        let fq = forcore::db::fts_query(&needle);
        let rows = match mode {
            "name" => case
                .db
                .search_name_page(source_id, volume_id, &needle, limit + 1, offset),
            "content" => case
                .db
                .search_content_page(source_id, volume_id, &fq, limit + 1, offset),
            _ => case
                .db
                .search_all_page(source_id, volume_id, &needle, &fq, limit + 1, offset),
        }
        .map_err(McpErr::from_anyhow)?;
        let more = rows.len() > limit;
        let with_snippet = mode == "content";
        let items: Vec<Value> = rows
            .iter()
            .take(limit)
            .map(|h| hit_json(h, with_snippet))
            .collect();
        Ok(envelope(items, offset, limit, more))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- read_file ----------------

#[derive(Deserialize)]
pub(crate) struct FileMcpQuery {
    volume_id: Option<i64>,
    path: Option<String>,
    mode: Option<String>,
    offset: Option<u64>,
    length: Option<usize>,
    limit: Option<usize>,
}

fn read_node_range(
    case: &ActiveCase,
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, McpErr> {
    if offset >= MAX_READ_WINDOW {
        return Err(McpErr::invalid("offset is beyond the readable window (8 MiB)"));
    }
    let size = node.size.max(0) as u64;
    if offset >= size || len == 0 {
        return Ok(Vec::new());
    }
    let want = len.min((size - offset) as usize);
    let end = offset + want as u64;
    let key = case.keys.get(&vol.id).cloned();
    let head = ops::read_node_head_key(src, vol, node, end as usize, key.as_ref())
        .map_err(McpErr::from_anyhow)?;
    let start = offset as usize;
    if start >= head.len() {
        return Ok(Vec::new());
    }
    let stop = (start + want).min(head.len());
    Ok(head[start..stop].to_vec())
}

fn hex_dump(bytes: &[u8], base_offset: u64) -> String {
    let mut out = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let off = base_offset + (i * 16) as u64;
        out.push_str(&format!("{off:08x}  "));
        for j in 0..16 {
            if j < chunk.len() {
                out.push_str(&format!("{:02x} ", chunk[j]));
            } else {
                out.push_str("   ");
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            out.push(if (0x20..=0x7e).contains(&b) {
                b as char
            } else {
                '.'
            });
        }
        out.push_str("|\n");
    }
    out
}

pub(crate) async fn api_mcp_file(
    State(st): State<App>,
    Query(q): Query<FileMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let vid = q
        .volume_id
        .ok_or_else(|| McpErr::invalid("volume_id is required"))?;
    let path = q
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpErr::invalid("path is required"))?
        .to_string();
    let mode = q.mode.unwrap_or_else(|| "text".to_string()).to_ascii_lowercase();
    let v = run_mcp(&st, move |case| {
        let (node, src, vol) = match load_node(case, vid, &path) {
            Ok(v) => v,
            Err(e) => return Err(McpErr::from_anyhow(e)),
        };
        if node.kind == KIND_DIR {
            return Err(McpErr::invalid("path is a directory"));
        }
        let mut out = Map::new();
        out.insert("node_id".into(), json!(node.id));
        out.insert("volume_id".into(), json!(vid));
        out.insert("path".into(), json!(node.path));
        out.insert("size".into(), json!(node.size));
        out.insert("mode".into(), json!(mode));
        let offset = q.offset.unwrap_or(0);
        out.insert("offset".into(), json!(offset));
        match mode.as_str() {
            "text" => {
                let len = q.length.unwrap_or(16384).clamp(1, 65536);
                let bytes = read_node_range(case, &src, &vol, &node, offset, len)?;
                let data = String::from_utf8_lossy(&bytes).to_string();
                let end = offset + bytes.len() as u64;
                let truncated = end < node.size.max(0) as u64;
                out.insert("data".into(), json!(data));
                out.insert("truncated".into(), json!(truncated));
                if truncated {
                    out.insert("next_offset".into(), json!(end));
                }
            }
            "hex" => {
                let len = q.length.unwrap_or(512).clamp(1, 4096);
                let bytes = read_node_range(case, &src, &vol, &node, offset, len)?;
                let end = offset + bytes.len() as u64;
                let truncated = end < node.size.max(0) as u64;
                out.insert("data".into(), json!(hex_dump(&bytes, offset)));
                out.insert("truncated".into(), json!(truncated));
                if truncated {
                    out.insert("next_offset".into(), json!(end));
                }
            }
            "strings" => {
                let limit = q.limit.unwrap_or(50).clamp(1, 200);
                let remaining = (node.size.max(0) as u64).saturating_sub(offset);
                let cap = (MAX_READ_WINDOW as usize).min(remaining as usize);
                let bytes = read_node_range(case, &src, &vol, &node, offset, cap)?;
                let res = forcore::inspect::extract_strings(&bytes, 4, limit + 1, bytes.len());
                let more = res.strings.len() > limit || res.truncated;
                let items: Vec<Value> = res
                    .strings
                    .into_iter()
                    .take(limit)
                    .map(|s| {
                        json!({
                            "offset": offset + s.offset,
                            "encoding": s.encoding,
                            "text": s.text,
                        })
                    })
                    .collect();
                out.insert("items".into(), Value::Array(items));
                out.insert("truncated".into(), json!(more));
            }
            "email" => {
                if !email::is_email_candidate(&node.name) {
                    return Err(McpErr::invalid(
                        "file is not an EML/MBOX message container",
                    ));
                }
                let limit = q.limit.unwrap_or(20).clamp(1, 50);
                let key = case.keys.get(&vid).cloned();
                let want = (node.size.max(0) as usize).min(email::MAX_MESSAGE_BYTES);
                let bytes = ops::read_node_head_key(&src, &vol, &node, want, key.as_ref())
                    .map_err(McpErr::from_anyhow)?;
                let msgs = email::parse_email_file(&node.name, &bytes);
                let start_idx = offset as usize;
                let more = msgs.len() > start_idx.saturating_add(limit);
                let mut items = Vec::new();
                for m in msgs.into_iter().skip(start_idx).take(limit) {
                    let (body, body_truncated) = truncate_bytes_str(&m.body_text, 2048);
                    let atts: Vec<Value> = m
                        .attachments
                        .iter()
                        .map(|a| json!({ "name": a.name, "mime": a.mime, "size": a.size }))
                        .collect();
                    items.push(json!({
                        "index": m.index,
                        "date": m.date,
                        "from": m.from,
                        "to": m.to,
                        "subject": m.subject,
                        "body_text": body,
                        "body_truncated": body_truncated,
                        "attachments": atts,
                        "raw_size": m.raw_size,
                        "truncated": m.truncated,
                    }));
                }
                out.insert("items".into(), Value::Array(items));
                out.insert("truncated".into(), json!(more));
                if more {
                    out.insert("next_offset".into(), json!(start_idx + limit));
                }
            }
            _ => return Err(McpErr::invalid("mode must be text|hex|strings|email")),
        }
        Ok(Value::Object(out))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- timeline ----------------

#[derive(Deserialize)]
pub(crate) struct TimelineMcpQuery {
    from: Option<i64>,
    to: Option<i64>,
    source_id: Option<i64>,
    deleted: Option<bool>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn api_mcp_timeline(
    State(st): State<App>,
    Query(q): Query<TimelineMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let from = q.from.unwrap_or(0);
    let to = q.to.unwrap_or(i64::MAX / 2);
    let deleted = q.deleted.unwrap_or(false);
    let source_id = q.source_id;
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        let rows = case
            .db
            .timeline_page(source_id, None, from, to, deleted, limit + 1, offset)
            .map_err(McpErr::from_anyhow)?;
        let more = rows.len() > limit;
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit)
            .map(|r| {
                json!({
                    "node_id": r.id,
                    "volume_id": r.volume_id,
                    "source_id": r.source_id,
                    "name": r.name,
                    "path": r.path,
                    "size": r.size,
                    "mtime": r.mtime,
                    "deleted": r.deleted,
                })
            })
            .collect();
        Ok(envelope(items, offset, limit, more))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- triage ----------------

fn flag_json(f: &triage::FlagFinding) -> Value {
    let mut m = Map::new();
    m.insert("value".into(), json!(f.value));
    m.insert("prefix".into(), json!(f.prefix));
    m.insert("confidence".into(), json!(f.confidence));
    m.insert("source_id".into(), json!(f.source_id));
    m.insert("volume_id".into(), json!(f.volume_id));
    if let Some(p) = &f.path {
        m.insert("path".into(), json!(p));
    }
    if let Some(n) = f.node_id {
        m.insert("node_id".into(), json!(n));
    }
    if f.deleted {
        m.insert("deleted".into(), json!(true));
    }
    if let Some(o) = f.offset {
        m.insert("offset".into(), json!(o));
    }
    if let Some(o) = f.in_file_offset {
        m.insert("in_file_offset".into(), json!(o));
    }
    Value::Object(m)
}

fn name_finding_json(f: &triage::NameFinding) -> Value {
    let mut m = Map::new();
    m.insert("path".into(), json!(f.path));
    m.insert("name".into(), json!(f.name));
    m.insert("node_id".into(), json!(f.node_id));
    m.insert("source_id".into(), json!(f.source_id));
    m.insert("volume_id".into(), json!(f.volume_id));
    if f.deleted {
        m.insert("deleted".into(), json!(true));
    }
    m.insert("size".into(), json!(f.size));
    m.insert("reason".into(), json!(f.reason));
    Value::Object(m)
}

fn mismatch_json(f: &triage::MismatchFinding) -> Value {
    let mut m = Map::new();
    m.insert("path".into(), json!(f.path));
    m.insert("name".into(), json!(f.name));
    m.insert("node_id".into(), json!(f.node_id));
    m.insert("source_id".into(), json!(f.source_id));
    m.insert("volume_id".into(), json!(f.volume_id));
    if f.deleted {
        m.insert("deleted".into(), json!(true));
    }
    m.insert("size".into(), json!(f.size));
    m.insert("file_type".into(), json!(f.file_type));
    m.insert("mime".into(), json!(f.mime));
    m.insert("reason".into(), json!(f.reason));
    Value::Object(m)
}

fn encrypted_json(f: &triage::EncryptedFinding) -> Value {
    let mut m = Map::new();
    m.insert("path".into(), json!(f.path));
    m.insert("name".into(), json!(f.name));
    m.insert("node_id".into(), json!(f.node_id));
    m.insert("source_id".into(), json!(f.source_id));
    m.insert("volume_id".into(), json!(f.volume_id));
    if f.deleted {
        m.insert("deleted".into(), json!(true));
    }
    m.insert("size".into(), json!(f.size));
    m.insert("reason".into(), json!(f.reason));
    Value::Object(m)
}

fn deleted_finding_json(f: &triage::DeletedFinding) -> Value {
    json!({
        "path": f.path,
        "name": f.name,
        "node_id": f.node_id,
        "source_id": f.source_id,
        "volume_id": f.volume_id,
        "size": f.size,
        "mtime": f.mtime,
        "inode": f.inode,
    })
}

fn triage_counts(tr: &TriageReport) -> Value {
    let candidates = tr
        .flags
        .iter()
        .filter(|f| f.confidence == "candidate")
        .count();
    json!({
        "flags": tr.flags.len(),
        "flag_candidates": candidates,
        "suspicious": tr.suspicious.len(),
        "mismatch": tr.mismatch.len(),
        "encrypted": tr.encrypted.len(),
        "interesting": tr.interesting.len(),
        "deleted": tr.deleted.len(),
    })
}

fn triage_top(tr: &TriageReport, top: usize) -> Value {
    json!({
        "flags": tr.flags.iter().take(top).map(flag_json).collect::<Vec<_>>(),
        "suspicious": tr.suspicious.iter().take(top).map(name_finding_json).collect::<Vec<_>>(),
        "mismatch": tr.mismatch.iter().take(top).map(mismatch_json).collect::<Vec<_>>(),
        "encrypted": tr.encrypted.iter().take(top).map(encrypted_json).collect::<Vec<_>>(),
        "interesting": tr.interesting.iter().take(top).map(name_finding_json).collect::<Vec<_>>(),
        "deleted": tr.deleted.iter().take(top).map(deleted_finding_json).collect::<Vec<_>>(),
    })
}

#[derive(Deserialize)]
pub(crate) struct TriageMcpReq {
    quick: Option<bool>,
    source_id: Option<i64>,
    top: Option<usize>,
}

pub(crate) async fn api_mcp_triage(
    State(st): State<App>,
    Json(req): Json<TriageMcpReq>,
) -> Result<Json<Value>, McpErr> {
    let quick = req.quick.unwrap_or(true);
    let top = req.top.unwrap_or(5).clamp(1, 10);
    let source_id = req.source_id;
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        let opts = triage::TriageOpts {
            source_id,
            quick,
            passphrase: None,
            keys: case.keys.clone(),
            rules: Some(effective_rules(&case.db)),
        };
        let rep = triage::run(&case.db, &opts).map_err(McpErr::from_anyhow)?;
        let out = {
            let mut m = Map::new();
            m.insert("generated_at".into(), json!(rep.generated_at));
            m.insert("quick".into(), json!(rep.quick));
            if let Some(sid) = rep.source_id {
                m.insert("source_id".into(), json!(sid));
            }
            m.insert("counts".into(), triage_counts(&rep));
            m.insert("top".into(), triage_top(&rep, top));
            m.insert(
                "notes".into(),
                json!(rep.notes.iter().take(20).cloned().collect::<Vec<_>>()),
            );
            m.insert("elapsed_ms".into(), json!(rep.stats.elapsed_ms));
            Value::Object(m)
        };
        case.last_triage = Some(rep);
        case.overview_cache = None;
        Ok(out)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub(crate) struct TriageFindingsQuery {
    #[serde(rename = "type")]
    kind: Option<String>,
    q: Option<String>,
    source_id: Option<i64>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn api_mcp_triage_findings(
    State(st): State<App>,
    Query(q): Query<TriageFindingsQuery>,
) -> Result<Json<Value>, McpErr> {
    let kind = q
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpErr::invalid("type is required"))?
        .to_ascii_lowercase();
    if !matches!(
        kind.as_str(),
        "flags" | "suspicious" | "mismatch" | "encrypted" | "interesting" | "deleted"
    ) {
        return Err(McpErr::invalid(
            "type must be flags|suspicious|mismatch|encrypted|interesting|deleted",
        ));
    }
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let needle = q.q.unwrap_or_default().trim().to_ascii_lowercase();
    let source_id = q.source_id;
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        let tr = case
            .last_triage
            .as_ref()
            .ok_or_else(|| McpErr::new("NO_TRIAGE", "no triage has been run yet"))?;
        let by_src = |sid: i64| source_id.map_or(true, |s| s == sid);
        let mut all: Vec<Value> = Vec::new();
        match kind.as_str() {
            "flags" => {
                for f in &tr.flags {
                    if !by_src(f.source_id) {
                        continue;
                    }
                    let path = f.path.as_deref().unwrap_or("");
                    if !q_matches(&needle, &[&f.value, &f.prefix, path]) {
                        continue;
                    }
                    all.push(flag_json(f));
                }
            }
            "suspicious" => {
                for f in &tr.suspicious {
                    if by_src(f.source_id) && q_matches(&needle, &[&f.path, &f.name, &f.reason]) {
                        all.push(name_finding_json(f));
                    }
                }
            }
            "mismatch" => {
                for f in &tr.mismatch {
                    if by_src(f.source_id)
                        && q_matches(&needle, &[&f.path, &f.name, &f.reason, &f.file_type, &f.mime])
                    {
                        all.push(mismatch_json(f));
                    }
                }
            }
            "encrypted" => {
                for f in &tr.encrypted {
                    if by_src(f.source_id) && q_matches(&needle, &[&f.path, &f.name, &f.reason]) {
                        all.push(encrypted_json(f));
                    }
                }
            }
            "interesting" => {
                for f in &tr.interesting {
                    if by_src(f.source_id) && q_matches(&needle, &[&f.path, &f.name, &f.reason]) {
                        all.push(name_finding_json(f));
                    }
                }
            }
            _ => {
                for f in &tr.deleted {
                    if by_src(f.source_id) && q_matches(&needle, &[&f.path, &f.name]) {
                        all.push(deleted_finding_json(f));
                    }
                }
            }
        }
        Ok(page_vec(all, offset, limit))
    })
    .await?;
    Ok(Json(v))
}

pub(crate) async fn api_mcp_triage_latest(State(st): State<App>) -> Result<Json<Value>, McpErr> {
    let v = run_mcp(&st, |case| {
        let tr = case
            .last_triage
            .as_ref()
            .ok_or_else(|| McpErr::new("NO_TRIAGE", "no triage has been run yet"))?;
        let mut m = Map::new();
        m.insert("generated_at".into(), json!(tr.generated_at));
        m.insert("quick".into(), json!(tr.quick));
        if let Some(sid) = tr.source_id {
            m.insert("source_id".into(), json!(sid));
        }
        m.insert("counts".into(), triage_counts(tr));
        m.insert("top".into(), triage_top(tr, 3));
        m.insert(
            "notes".into(),
            json!(tr.notes.iter().take(10).cloned().collect::<Vec<_>>()),
        );
        m.insert("elapsed_ms".into(), json!(tr.stats.elapsed_ms));
        Ok(Value::Object(m))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- grep_raw ----------------

#[derive(Deserialize)]
pub(crate) struct GrepMcpReq {
    pattern: Option<String>,
    patterns: Option<Vec<String>>,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    limit: Option<usize>,
    context_bytes: Option<usize>,
}

pub(crate) async fn api_mcp_grep(
    State(st): State<App>,
    Json(req): Json<GrepMcpReq>,
) -> Result<Json<Value>, McpErr> {
    let mut raw_patterns: Vec<String> = Vec::new();
    if let Some(p) = req.pattern {
        if !p.is_empty() {
            raw_patterns.push(p);
        }
    }
    if let Some(ps) = req.patterns {
        for p in ps {
            if !p.is_empty() {
                raw_patterns.push(p);
            }
        }
    }
    if raw_patterns.is_empty() {
        return Err(McpErr::invalid("pattern or patterns is required"));
    }
    if raw_patterns.len() > MAX_GREP_PATTERNS {
        return Err(McpErr::invalid(format!(
            "too many patterns (max {MAX_GREP_PATTERNS})"
        )));
    }
    for p in &raw_patterns {
        if p.as_bytes().len() > MAX_PATTERN_BYTES {
            return Err(McpErr::invalid(format!(
                "pattern is too long (max {MAX_PATTERN_BYTES} bytes)"
            )));
        }
    }
    let limit = clamp_limit(req.limit, 20, MAX_LIMIT);
    let context_bytes = req.context_bytes.unwrap_or(0).min(MAX_GREP_CONTEXT);
    let source_id = req.source_id;
    let volume_id = req.volume_id;
    let patterns: Vec<Vec<u8>> = raw_patterns
        .iter()
        .map(|p| p.as_bytes().to_vec())
        .collect();
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        let volume_id = validate_volume(&case.db, volume_id)?;
        let mut targets: Vec<(SourceRec, VolumeRec)> = Vec::new();
        for s in case.db.sources().map_err(McpErr::from_anyhow)? {
            if let Some(sid) = source_id {
                if s.id != sid {
                    continue;
                }
            }
            for vol in case.db.volumes(s.id).map_err(McpErr::from_anyhow)? {
                if let Some(vid) = volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                targets.push((s.clone(), vol));
            }
        }
        if let Some(vid) = volume_id {
            if targets.is_empty() {
                return Err(McpErr::not_found(format!("volume #{vid} not found")));
            }
        }
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs(GREP_TIMEOUT_SECS);
        let mut hits: Vec<Value> = Vec::new();
        let mut truncated = false;
        let mut timed_out = false;
        let mut notes: Vec<String> = Vec::new();
        let mut scanned_bytes = 0u64;
        'outer: for (src, vol) in targets {
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            let locked = vol.fs_type == "luks"
                || (vol.luks_meta().is_some() && !case.keys.contains_key(&vol.id));
            if locked {
                notes.push(format!("skipped locked LUKS volume #{}", vol.id));
                continue;
            }
            if hits.len() >= limit {
                truncated = true;
                break;
            }
            let img = match forcore::image::Image::open(&src.path) {
                Ok(i) => i,
                Err(e) => {
                    notes.push(format!("cannot open source #{}: {e}", src.id));
                    continue;
                }
            };
            let view = match ops::open_view_with_key(&img, &vol, case.keys.get(&vol.id)) {
                Ok(v) => v,
                Err(e) => {
                    notes.push(format!("skipped volume #{}: {e}", vol.id));
                    continue;
                }
            };
            let remaining = limit - hits.len();
            let opts = ScanOpts {
                chunk: 4 << 20,
                threads: 0,
                max_hits: remaining + 1,
                context: context_bytes,
            };
            let r = match scan_view(&view, &patterns, &opts, Some(deadline)) {
                Ok(r) => r,
                Err(e) => return Err(McpErr::from_anyhow(e)),
            };
            scanned_bytes += r.bytes;
            if r.timed_out {
                timed_out = true;
            }
            for h in &r.hits {
                if hits.len() >= limit {
                    truncated = true;
                    break;
                }
                let mut hm = Map::new();
                hm.insert("volume_id".into(), json!(vol.id));
                hm.insert("source_id".into(), json!(src.id));
                hm.insert("offset".into(), json!(h.offset));
                hm.insert("pattern".into(), json!(raw_patterns[h.pattern]));
                if context_bytes > 0 {
                    hm.insert("context".into(), json!(h.context));
                }
                hits.push(Value::Object(hm));
            }
            if r.truncated && r.hits.len() > remaining {
                truncated = true;
            }
            if timed_out || hits.len() >= limit {
                if timed_out || r.truncated {
                    truncated = truncated || r.truncated;
                }
                if timed_out {
                    break 'outer;
                }
            }
        }
        let returned = hits.len();
        let mut out = Map::new();
        out.insert("items".into(), Value::Array(hits));
        out.insert("returned".into(), json!(returned));
        out.insert("truncated".into(), json!(truncated));
        out.insert("timed_out".into(), json!(timed_out));
        out.insert("scanned_bytes".into(), json!(scanned_bytes));
        out.insert("elapsed_ms".into(), json!(t0.elapsed().as_millis() as u64));
        if !notes.is_empty() {
            out.insert("notes".into(), json!(notes));
        }
        Ok(Value::Object(out))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- list_artifacts ----------------

#[derive(Deserialize)]
pub(crate) struct ArtifactsMcpQuery {
    #[serde(rename = "type")]
    kind: Option<String>,
    subtype: Option<String>,
    q: Option<String>,
    source_id: Option<i64>,
    limit: Option<usize>,
    cursor: Option<String>,
}

fn email_item(m: &email::EmailSummary) -> Value {
    let mut out = Map::new();
    out.insert("node_id".into(), json!(m.node_id));
    out.insert("volume_id".into(), json!(m.volume_id));
    out.insert("source_id".into(), json!(m.source_id));
    out.insert("path".into(), json!(m.path));
    out.insert("index".into(), json!(m.index));
    out.insert("date".into(), json!(m.date));
    out.insert("from".into(), json!(m.from));
    out.insert("to".into(), json!(m.to));
    out.insert("subject".into(), json!(m.subject));
    out.insert("attachments".into(), json!(m.attachments));
    out.insert("size".into(), json!(m.size));
    if m.truncated {
        out.insert("truncated".into(), json!(true));
    }
    Value::Object(out)
}

fn get_or_scan_email(case: &ActiveCase) -> Result<email::EmailScan, McpErr> {
    let sig = case.db.artifact_sig().map_err(McpErr::from_anyhow)?;
    if let Ok(Some(data)) = case.db.artifact_get("email", &sig) {
        if let Ok(scan) = serde_json::from_str::<email::EmailScan>(&data) {
            return Ok(scan);
        }
    }
    let scan = email::scan_case(&case.db, &case.keys).map_err(McpErr::from_anyhow)?;
    let val = serde_json::to_value(&scan).map_err(|e| McpErr::from_anyhow(e.into()))?;
    let _ = case
        .db
        .artifact_put("email", &sig, &serde_json::to_string(&val).unwrap_or_default());
    Ok(scan)
}

fn get_or_scan_web(case: &ActiveCase) -> Result<web::WebScan, McpErr> {
    let sig = case.db.artifact_sig().map_err(McpErr::from_anyhow)?;
    if let Ok(Some(data)) = case.db.artifact_get("web", &sig) {
        if let Ok(scan) = serde_json::from_str::<web::WebScan>(&data) {
            return Ok(scan);
        }
    }
    let scan = web::scan_case(&case.db, &case.keys).map_err(McpErr::from_anyhow)?;
    let val = serde_json::to_value(&scan).map_err(|e| McpErr::from_anyhow(e.into()))?;
    let _ = case
        .db
        .artifact_put("web", &sig, &serde_json::to_string(&val).unwrap_or_default());
    Ok(scan)
}

pub(crate) async fn api_mcp_artifacts(
    State(st): State<App>,
    Query(q): Query<ArtifactsMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let kind = q
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpErr::invalid("type is required"))?
        .to_ascii_lowercase();
    if !matches!(kind.as_str(), "email" | "web" | "deleted" | "carved") {
        return Err(McpErr::invalid("type must be email|web|deleted|carved"));
    }
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let needle = q.q.unwrap_or_default().trim().to_ascii_lowercase();
    let source_id = q.source_id;
    let subtype = q.subtype.unwrap_or_default().to_ascii_lowercase();
    let v = run_mcp(&st, move |case| {
        let source_id = validate_source(&case.db, source_id)?;
        match kind.as_str() {
            "email" => {
                let scan = get_or_scan_email(case)?;
                let all: Vec<Value> = scan
                    .messages
                    .iter()
                    .filter(|m| source_id.map_or(true, |s| s == m.source_id))
                    .filter(|m| {
                        let atts = m.attachments.join(" ");
                        q_matches(
                            &needle,
                            &[
                                &m.subject,
                                &m.from,
                                &m.to,
                                &m.date,
                                &m.path,
                                &m.name,
                                &atts,
                            ],
                        )
                    })
                    .map(email_item)
                    .collect();
                Ok(page_vec(all, offset, limit))
            }
            "web" => {
                let scan = get_or_scan_web(case)?;
                let sub = if subtype.is_empty() {
                    "history"
                } else {
                    subtype.as_str()
                };
                let all: Vec<Value> = match sub {
                    "history" => scan
                        .history
                        .iter()
                        .filter(|r| source_id.map_or(true, |s| s == r.source_id))
                        .filter(|r| q_matches(&needle, &[&r.url, &r.title, &r.host, &r.path]))
                        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                        .collect(),
                    "downloads" => scan
                        .downloads
                        .iter()
                        .filter(|r| source_id.map_or(true, |s| s == r.source_id))
                        .filter(|r| {
                            q_matches(
                                &needle,
                                &[&r.url, &r.host, &r.target_path, &r.state, &r.path],
                            )
                        })
                        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                        .collect(),
                    "bookmarks" => scan
                        .bookmarks
                        .iter()
                        .filter(|r| source_id.map_or(true, |s| s == r.source_id))
                        .filter(|r| {
                            q_matches(&needle, &[&r.title, &r.url, &r.host, &r.folder, &r.path])
                        })
                        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                        .collect(),
                    "search" => scan
                        .search
                        .iter()
                        .filter(|r| source_id.map_or(true, |s| s == r.source_id))
                        .filter(|r| {
                            q_matches(&needle, &[&r.query, &r.url, &r.engine, &r.path])
                        })
                        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                        .collect(),
                    _ => {
                        return Err(McpErr::invalid(
                            "subtype must be history|downloads|bookmarks|search",
                        ))
                    }
                };
                Ok(page_vec(all, offset, limit))
            }
            "deleted" => {
                let (total, rows) = case
                    .db
                    .deleted_files_page(
                        source_id,
                        if needle.is_empty() { None } else { Some(needle.as_str()) },
                        limit + 1,
                        offset,
                    )
                    .map_err(McpErr::from_anyhow)?;
                let more = rows.len() > limit;
                let items: Vec<Value> = rows
                    .into_iter()
                    .take(limit)
                    .map(|r| {
                        json!({
                            "node_id": r.node.id,
                            "volume_id": r.volume_id,
                            "source_id": r.source_id,
                            "name": r.node.name,
                            "path": r.node.path,
                            "size": r.node.size,
                            "mtime": r.node.mtime,
                            "deleted": true,
                        })
                    })
                    .collect();
                let mut env = envelope(items, offset, limit, more);
                env["total"] = json!(total);
                Ok(env)
            }
            "carved" => {
                let cached = case.last_carved.as_ref().ok_or_else(|| {
                    McpErr::not_found("no carved results cached (run Carve in the UI first)")
                })?;
                let files = cached
                    .get("files")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let all: Vec<Value> = files
                    .into_iter()
                    .filter(|f| {
                        source_id.map_or(true, |s| {
                            f.get("source_id").and_then(Value::as_i64) == Some(s)
                        })
                    })
                    .filter(|f| {
                        if needle.is_empty() {
                            return true;
                        }
                        let hay = format!(
                            "{} {} {}",
                            f.get("kind").and_then(Value::as_str).unwrap_or(""),
                            f.get("ext").and_then(Value::as_str).unwrap_or(""),
                            f.get("offset").and_then(Value::as_u64).unwrap_or(0)
                        );
                        hay.to_ascii_lowercase().contains(&needle)
                    })
                    .map(|f| {
                        let mut m = Map::new();
                        for k in ["volume_id", "source_id", "kind", "ext", "offset", "size"] {
                            if let Some(v) = f.get(k) {
                                m.insert(k.to_string(), v.clone());
                            }
                        }
                        Value::Object(m)
                    })
                    .collect();
                Ok(page_vec(all, offset, limit))
            }
            _ => unreachable!(),
        }
    })
    .await?;
    Ok(Json(v))
}

// ---------------- list_annotations ----------------

#[derive(Deserialize)]
pub(crate) struct AnnotationsMcpQuery {
    kind: Option<String>,
    q: Option<String>,
    node_id: Option<i64>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn api_mcp_annotations(
    State(st): State<App>,
    Query(q): Query<AnnotationsMcpQuery>,
) -> Result<Json<Value>, McpErr> {
    let kind = q
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpErr::invalid("kind is required"))?
        .to_ascii_lowercase();
    if !matches!(kind.as_str(), "tag" | "note") {
        return Err(McpErr::invalid("kind must be tag|note"));
    }
    let limit = clamp_limit(q.limit, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = decode_cursor(q.cursor.as_deref())?;
    let needle = q.q.unwrap_or_default().trim().to_ascii_lowercase();
    let node_id = q.node_id;
    let v = run_mcp(&st, move |case| {
        if let Some(nid) = node_id {
            if case.db.node_by_id(nid).map_err(McpErr::from_anyhow)?.is_none() {
                return Err(McpErr::not_found(format!("node #{nid} not found")));
            }
        }
        let all: Vec<Value> = if kind == "tag" {
            let mut tags = case.db.all_tags().map_err(McpErr::from_anyhow)?;
            tags.sort_by(|a, b| b.id.cmp(&a.id));
            tags.into_iter()
                .filter(|t| node_id.map_or(true, |n| t.node_id == n))
                .filter(|t| q_matches(&needle, &[&t.label, &t.path, &t.name]))
                .map(|t| {
                    let mut m = Map::new();
                    m.insert("id".into(), json!(t.id));
                    m.insert("node_id".into(), json!(t.node_id));
                    m.insert("label".into(), json!(t.label));
                    m.insert("created_at".into(), json!(t.created_at));
                    m.insert("path".into(), json!(t.path));
                    m.insert("name".into(), json!(t.name));
                    m.insert("volume_id".into(), json!(t.volume_id));
                    m.insert("source_id".into(), json!(t.source_id));
                    if t.deleted {
                        m.insert("deleted".into(), json!(true));
                    }
                    Value::Object(m)
                })
                .collect()
        } else {
            let mut notes = case.db.all_notes().map_err(McpErr::from_anyhow)?;
            notes.sort_by(|a, b| b.id.cmp(&a.id));
            notes
                .into_iter()
                .filter(|n| node_id.map_or(true, |id| n.node_id == id))
                .filter(|n| q_matches(&needle, &[&n.body, &n.path, &n.name]))
                .map(|n| {
                    let mut m = Map::new();
                    m.insert("id".into(), json!(n.id));
                    m.insert("node_id".into(), json!(n.node_id));
                    let (body, body_trunc) = truncate_bytes_str(&n.body, 4096);
                    m.insert("body".into(), json!(body));
                    if body_trunc {
                        m.insert("body_truncated".into(), json!(true));
                    }
                    m.insert("created_at".into(), json!(n.created_at));
                    m.insert("updated_at".into(), json!(n.updated_at));
                    m.insert("path".into(), json!(n.path));
                    m.insert("name".into(), json!(n.name));
                    m.insert("volume_id".into(), json!(n.volume_id));
                    m.insert("source_id".into(), json!(n.source_id));
                    if n.deleted {
                        m.insert("deleted".into(), json!(true));
                    }
                    Value::Object(m)
                })
                .collect()
        };
        Ok(page_vec(all, offset, limit))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- MCP UI setup helpers ----------------

fn harnesses_json(home: &Path) -> Vec<Value> {
    formcp::install::detect(home)
        .iter()
        .map(|h| serde_json::to_value(h).unwrap_or(Value::Null))
        .collect()
}

pub(crate) async fn api_mcp_ui_status(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let active = {
        let g = st.active.lock().unwrap();
        g.as_ref().map(|c| {
            (
                case_id_string(c.id.as_deref(), &c.path),
                c.title.clone(),
                std::fs::canonicalize(&c.path)
                    .unwrap_or_else(|_| c.path.clone())
                    .to_string_lossy()
                    .to_string(),
            )
        })
    };
    let state_file = st.state_file.to_string_lossy().to_string();
    let home = formcp::install::home_dir();
    let harnesses = harnesses_json(&home);
    let snippets = formcp::install::print_configs(&state_file);
    let mut out = Map::new();
    out.insert("port".into(), json!(st.port));
    out.insert("state_file".into(), json!(state_file));
    out.insert("case_open".into(), json!(active.is_some()));
    if let Some((id, title, path)) = active {
        out.insert(
            "case".into(),
            json!({ "id": id, "title": title, "path": path }),
        );
    }
    let mcp_bin = formcp::install::mcp_bin();
    out.insert("command".into(), json!(mcp_bin));
    out.insert("env_var".into(), json!("FORLITE_STATE_FILE"));
    out.insert(
        "manual".into(),
        json!({
            "command": mcp_bin,
            "args": ["--state-file", st.state_file.to_string_lossy()],
            "env": { "FORLITE_STATE_FILE": st.state_file.to_string_lossy() },
        }),
    );
    out.insert("harnesses".into(), Value::Array(harnesses));
    out.insert(
        "snippets".into(),
        serde_json::to_value(&snippets).unwrap_or(Value::Null),
    );
    out.insert("print_config_command".into(), json!("forlite-mcp print-config"));
    Ok(Json(Value::Object(out)))
}

#[derive(Deserialize)]
pub(crate) struct InstallReq {
    harness: Option<String>,
}

pub(crate) async fn api_mcp_ui_install(
    State(st): State<App>,
    Json(req): Json<InstallReq>,
) -> Result<Json<Value>, ApiErr> {
    let state_file = st.state_file.to_string_lossy().to_string();
    let home = formcp::install::home_dir();
    let results = if let Some(id) = req.harness.as_deref() {
        let ids = formcp::install::harness_ids();
        if !ids.iter().any(|x| *x == id) {
            return Err(ApiErr(anyhow::anyhow!("unknown harness `{id}`")));
        }
        vec![formcp::install::install_harness(&home, id, &state_file)]
    } else {
        formcp::install::install_detected(&home, &state_file)
    };
    let harnesses = harnesses_json(&home);
    Ok(Json(json!({
        "results": serde_json::to_value(&results).unwrap_or(Value::Null),
        "harnesses": harnesses,
    })))
}

pub(crate) async fn api_mcp_ui_disconnect(
    State(_st): State<App>,
    Json(req): Json<InstallReq>,
) -> Result<Json<Value>, ApiErr> {
    let home = formcp::install::home_dir();
    let results = if let Some(id) = req.harness.as_deref() {
        let ids = formcp::install::harness_ids();
        if !ids.iter().any(|x| *x == id) {
            return Err(ApiErr(anyhow::anyhow!("unknown harness `{id}`")));
        }
        vec![formcp::install::disconnect_harness(&home, id)]
    } else {
        formcp::install::disconnect_detected(&home)
    };
    let harnesses = harnesses_json(&home);
    Ok(Json(json!({
        "results": serde_json::to_value(&results).unwrap_or(Value::Null),
        "harnesses": harnesses,
    })))
}

// ---------------- tests ----------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::{build_router, ActiveCase, App};
    use axum::body::Body;
    use axum::http::Request;
    use axum::Router;
    use base64::Engine;
    use serde_json::Value;
    use tower::ServiceExt;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn tmpdir(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!(
            "forlite_mcp_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn exfat_ts() -> u32 {
        (43 << 25) | (5 << 21) | (1 << 16) | (12 << 11)
    }

    fn utf16z(s: &str, max_units: usize) -> Vec<u8> {
        let mut v = vec![0u8; max_units * 2];
        for (i, u) in s.encode_utf16().take(max_units).enumerate() {
            v[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        v
    }

    fn make_exfat_files(path: &Path, files: &[(&str, &[u8])]) {
        let bps = 512usize;
        let spc = 2usize;
        let cluster_size = bps * spc;
        let total_sectors = 8192usize;
        let fat_offset = 24usize;
        let fat_length = 32usize;
        let heap_offset = fat_offset + fat_length;
        let cluster_count = ((total_sectors - heap_offset) * bps / cluster_size) as u32;
        let mut img = vec![0u8; total_sectors * bps];
        {
            let b = &mut img[0..512];
            b[3..11].copy_from_slice(b"EXFAT   ");
            b[72..80].copy_from_slice(&(total_sectors as u64).to_le_bytes());
            b[80..84].copy_from_slice(&(fat_offset as u32).to_le_bytes());
            b[84..88].copy_from_slice(&(fat_length as u32).to_le_bytes());
            b[88..92].copy_from_slice(&(heap_offset as u32).to_le_bytes());
            b[92..96].copy_from_slice(&cluster_count.to_le_bytes());
            b[96..100].copy_from_slice(&2u32.to_le_bytes());
            b[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
            b[108] = 9;
            b[109] = 1;
            b[110] = 1;
            b[111] = 0x80;
            b[510] = 0x55;
            b[511] = 0xAA;
        }
        let cluster_off = |c: u32| heap_offset * bps + (c as usize - 2) * cluster_size;
        img[fat_offset * bps + 2 * 4..fat_offset * bps + 2 * 4 + 4]
            .copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let mut entries: Vec<[u8; 32]> = Vec::new();
        let mut label = [0u8; 32];
        label[0] = 0x83;
        label[1] = 6;
        label[2..2 + 12].copy_from_slice(&utf16z("MCPVOL", 6));
        entries.push(label);

        let mut next_cluster = 3u32;
        for (name, data) in files {
            let len = data.len();
            let start = next_cluster;
            let clusters = ((len.max(1) + cluster_size - 1) / cluster_size) as u32;
            let off = cluster_off(start);
            img[off..off + len].copy_from_slice(data);
            next_cluster += clusters;

            let mut e = [0u8; 32];
            e[0] = 0x85;
            e[1] = 2;
            e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
            let ts = exfat_ts().to_le_bytes();
            e[8..12].copy_from_slice(&ts);
            e[12..16].copy_from_slice(&ts);
            e[16..20].copy_from_slice(&ts);

            let mut s = [0u8; 32];
            s[0] = 0xC0;
            s[1] = 0x02;
            s[3] = name.encode_utf16().count() as u8;
            s[20..24].copy_from_slice(&start.to_le_bytes());
            s[24..32].copy_from_slice(&(len as u64).to_le_bytes());

            let mut n = [0u8; 32];
            n[0] = 0xC1;
            let nb = utf16z(name, 15);
            n[2..2 + nb.len()].copy_from_slice(&nb);
            entries.push(e);
            entries.push(s);
            entries.push(n);
        }
        let root_off = cluster_off(2);
        for (i, e) in entries.iter().enumerate() {
            img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
        }
        std::fs::write(path, &img).unwrap();
    }

    struct TestCtx {
        dir: PathBuf,
        app: Router,
        token: String,
        port: u16,
        state_file: PathBuf,
        volume_id: i64,
        node_ids: HashMap<String, i64>,
        case_path: PathBuf,
        evidence_path: PathBuf,
        evidence_before: Vec<u8>,
    }

    const TEST_TOKEN: &str = "mcp-test-token-123";

    fn new_ctx(tag: &str, with_active: bool) -> TestCtx {
        let dir = tmpdir(tag);
        let cases_dir = dir.join("cases");
        std::fs::create_dir_all(&cases_dir).unwrap();
        let case_path = cases_dir.join("case-one.db");
        let evidence_path = dir.join("disk.img");
        let big: Vec<u8> = b"abc needle\0".repeat(20_000);
        let jpg: Vec<u8> = {
            let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
            v.extend_from_slice(b"JFIF\0");
            v.extend_from_slice(&[0x11; 64]);
            v
        };
        make_exfat_files(
            &evidence_path,
            &[
                ("hello.txt", b"hello forlite mcp needle"),
                ("notes.txt", b"alpha flag{test_mcp} and needle"),
                ("photo.jpg", &jpg),
                ("big.bin", &big),
            ],
        );
        let evidence_before = std::fs::read(&evidence_path).unwrap();
        let mut db = Db::open(&case_path).unwrap();
        ops::add_source(&mut db, &evidence_path, &case_path).unwrap();
        let src = db.sources().unwrap().into_iter().next().unwrap();
        let vol = db.volumes(src.id).unwrap().into_iter().next().unwrap();
        let volume_id = vol.id;
        let mut node_ids = HashMap::new();
        for name in ["hello.txt", "notes.txt", "photo.jpg", "big.bin"] {
            let n = db.find_path(volume_id, &format!("/{name}")).unwrap().unwrap();
            node_ids.insert(name.to_string(), n.id);
        }
        drop(db);

        let active = if with_active {
            Some(ActiveCase {
                id: Some("case-one".to_string()),
                title: "MCP Test".to_string(),
                path: case_path.clone(),
                db: Db::open(&case_path).unwrap(),
                keys: HashMap::new(),
                overview_cache: None,
                last_triage: None,
                last_carved: None,
            })
        } else {
            None
        };
        let token = TEST_TOKEN.to_string();
        let port = 45678u16;
        let state_file = dir.join("state").join("active.json");
        if active.is_some() {
            write_active_state(&state_file, port, &token, "case-one", &case_path).unwrap();
        }
        let (events, _) = tokio::sync::broadcast::channel::<String>(8);
        let (shutdown, _) = tokio::sync::watch::channel(false);
        let app_state = App {
            cases_dir,
            active: Arc::new(Mutex::new(active)),
            token: Arc::new(token.clone()),
            events,
            shutdown,
            port,
            state_file: state_file.clone(),
        };
        let app = build_router(app_state);
        TestCtx {
            dir,
            app,
            token,
            port,
            state_file,
            volume_id,
            node_ids,
            case_path,
            evidence_path,
            evidence_before,
        }
    }

    async fn call(
        app: &Router,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(t) = token {
            b = b.header("x-forlite-token", t);
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let resp = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, val)
    }

    fn err_code(v: &Value) -> &str {
        v.get("code").and_then(Value::as_str).unwrap_or("")
    }

    fn check_evidence_unchanged(ctx: &TestCtx) {
        let after = std::fs::read(&ctx.evidence_path).unwrap();
        assert_eq!(ctx.evidence_before, after, "evidence image changed");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_auth_is_header_only_and_no_active_case_errors() {
        // No case open, no state file: MCP endpoints return NO_ACTIVE_CASE (409).
        let ctx = new_ctx("noauth", false);
        let (s, v) = call(
            &ctx.app,
            "GET",
            "/api/mcp/state",
            Some(&ctx.token),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(err_code(&v), "NO_ACTIVE_CASE");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/overview", Some(&ctx.token), None).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(err_code(&v), "NO_ACTIVE_CASE");

        // Auth required on /api/mcp/*, header only.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/state", None, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(err_code(&v), "UNAUTHENTICATED");
        let (s, _) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/state?token={}", ctx.token),
            None,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, _) = call(&ctx.app, "GET", "/api/mcp/status", None, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, v) = call(&ctx.app, "POST", "/api/mcp/triage", Some(&ctx.token), Some(json!({}))).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(err_code(&v), "NO_ACTIVE_CASE");

        // UI status endpoint reports no open case and all seven harnesses.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/status", Some(&ctx.token), None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["case_open"], json!(false));
        assert_eq!(v["harnesses"].as_array().unwrap().len(), 7);
        assert!(v["snippets"].as_array().unwrap().len() >= 3);
        assert_eq!(v["command"], json!("forlite-mcp"));

        // Existing UI endpoint token auth (query string) still works for non-MCP routes.
        let ctx2 = new_ctx("auth", true);
        let (s, _) = call(&ctx2.app, "GET", "/api/mcp/state", None, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, _) = call(
            &ctx2.app,
            "GET",
            &format!("/api/mcp/state?token={}", ctx2.token),
            None,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, _) = call(&ctx2.app, "GET", "/api/mcp/state", Some("wrong-token"), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, v) = call(&ctx2.app, "GET", "/api/mcp/state", Some(&ctx2.token), None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["case_id"], json!("case-one"));
        assert_eq!(v["counts"]["files"], json!(4));
        assert_eq!(v["sources"][0]["volumes"][0]["fs_type"], json!("exfat"));
        let (s, v) = call(
            &ctx2.app,
            "GET",
            &format!("/api/state?token={}", ctx2.token),
            None,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(v.get("sources").is_some());
        check_evidence_unchanged(&ctx2);
    }

    #[test]
    fn active_state_file_permissions_and_ownership() {
        let ctx = new_ctx("state", true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let fmode = std::fs::metadata(&ctx.state_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(fmode, 0o600);
            let dmode = std::fs::metadata(ctx.state_file.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dmode, 0o700);
        }
        let raw = std::fs::read_to_string(&ctx.state_file).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["schema_version"], json!(1));
        assert_eq!(v["port"], json!(ctx.port));
        assert_eq!(v["token"], json!(ctx.token));
        assert_eq!(v["pid"], json!(std::process::id()));
        assert_eq!(v["case_id"], json!("case-one"));
        assert!(Path::new(v["case_path"].as_str().unwrap()).is_absolute());
        assert!(v["opened_at"].as_i64().is_some());
        assert!(v["updated_at"].as_i64().is_some());

        // Re-writing the same case preserves opened_at.
        let mut patched = v.clone();
        patched["opened_at"] = json!(123456);
        std::fs::write(&ctx.state_file, serde_json::to_string(&patched).unwrap()).unwrap();
        write_active_state(&ctx.state_file, ctx.port, &ctx.token, "case-one", &ctx.case_path).unwrap();
        let v2: Value =
            serde_json::from_str(&std::fs::read_to_string(&ctx.state_file).unwrap()).unwrap();
        assert_eq!(v2["opened_at"], json!(123456));

        // Another instance overwrites the single active slot (last wins).
        write_active_state(&ctx.state_file, 45679, "other-token", "case-two", &ctx.case_path).unwrap();
        // Old instance closing must not remove the new owner's state.
        remove_active_state_if_owner(&ctx.state_file, std::process::id(), ctx.port, &ctx.token);
        assert!(ctx.state_file.is_file());
        let v3: Value =
            serde_json::from_str(&std::fs::read_to_string(&ctx.state_file).unwrap()).unwrap();
        assert_eq!(v3["port"], json!(45679));
        assert_eq!(v3["token"], json!("other-token"));
        assert_eq!(v3["case_id"], json!("case-two"));
        // Wrong token / port does not remove; exact owner does.
        remove_active_state_if_owner(&ctx.state_file, std::process::id(), 45679, "wrong");
        assert!(ctx.state_file.is_file());
        remove_active_state_if_owner(&ctx.state_file, std::process::id() + 1, 45679, "other-token");
        assert!(ctx.state_file.is_file());
        remove_active_state_if_owner(&ctx.state_file, std::process::id(), 45679, "other-token");
        assert!(!ctx.state_file.exists());
        let _ = &ctx.dir;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_pagination_cursors_and_limits() {
        let ctx = new_ctx("page", true);
        let tok = Some(ctx.token.as_str());
        let vid = ctx.volume_id;

        // list_tree limit=2, follow cursor for the remaining rows.
        let (s, p1) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&limit=2"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(p1["returned"], json!(2));
        assert_eq!(p1["items"].as_array().unwrap().len(), 2);
        assert_eq!(p1["truncated"], json!(true));
        let cur = p1["next_cursor"].as_str().unwrap().to_string();
        let (s, p2) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&limit=2&cursor={cur}"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(p2["returned"], json!(2));
        assert_eq!(p2["truncated"], json!(false));
        assert!(p2.get("next_cursor").is_none());
        let mut names: Vec<String> = p1["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(p2["items"].as_array().unwrap().iter())
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["big.bin", "hello.txt", "notes.txt", "photo.jpg"]);
        // stable order: name COLLATE NOCASE, id
        let mut sorted = names.clone();
        sorted.sort_by_key(|s| s.to_ascii_lowercase());
        assert_eq!(names, sorted);

        // Cursor invalid / wrong version -> INVALID_ARGUMENT (400).
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&cursor=not-base64"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let bad_ver = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"v":9,"o":0}"#);
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&cursor={bad_ver}"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");

        // limit clamp: 0 -> at least 1; huge -> <= 100.
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&limit=0"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/tree?volume_id={vid}&limit=9999"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["returned"].as_u64().unwrap() <= 100);
        let (s, v) = call(&ctx.app, "GET", &format!("/api/mcp/tree?volume_id={vid}&path=/nope"), tok, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/tree?volume_id=99999", tok, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/tree", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");

        // search paging + snippet only in content mode.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/search?q=needle&mode=all&limit=1", tok, None).await;
        assert_eq!(s, StatusCode::OK, "body: {v}");
        assert_eq!(v["returned"], json!(1));
        assert_eq!(v["truncated"], json!(true));
        assert!(v["next_cursor"].is_string());
        assert!(v["items"][0].get("snippet").is_none());
        let cur = v["next_cursor"].as_str().unwrap().to_string();
        let (s, v2) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/search?q=needle&mode=all&limit=1&cursor={cur}"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_ne!(v["items"][0]["node_id"], v2["items"][0]["node_id"]);
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/search?q=needle&mode=content&limit=1", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        assert!(v["items"][0]["snippet"].is_string());
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/search?mode=all", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/search?q=x&mode=bogus", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/search?q=x&source_id=9999", tok, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");

        // timeline paging.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/timeline?limit=1", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        assert_eq!(v["truncated"], json!(true));
        assert!(v["next_cursor"].is_string());
        let cur = v["next_cursor"].as_str().unwrap().to_string();
        let (s, v2) = call(&ctx.app, "GET", &format!("/api/mcp/timeline?limit=1&cursor={cur}"), tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v2["returned"], json!(1));
        assert_ne!(v["items"][0]["node_id"], v2["items"][0]["node_id"]);

        // annotations envelope empty.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/annotations?kind=tag", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(0));
        assert_eq!(v["truncated"], json!(false));
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/annotations?kind=bogus", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        check_evidence_unchanged(&ctx);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_read_file_clamps_triage_and_grep() {
        let ctx = new_ctx("read", true);
        let tok = Some(ctx.token.as_str());
        let vid = ctx.volume_id;
        let hello = ctx.node_ids["hello.txt"];

        // Text: length clamped to 65536; next_offset present.
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/big.bin&mode=text&length=999999"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["mode"], json!("text"));
        assert_eq!(v["data"].as_str().unwrap().len(), 65536);
        assert_eq!(v["truncated"], json!(true));
        assert_eq!(v["next_offset"], json!(65536));
        // Text default length is 16384.
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/big.bin&mode=text"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["data"].as_str().unwrap().len(), 16384);
        assert_eq!(v["next_offset"], json!(16384));

        // Hex: default 512 bytes (32 lines); clamped max 4096 bytes (256 lines).
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/big.bin&mode=hex"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let lines = v["data"].as_str().unwrap().lines().count();
        assert_eq!(lines, 32);
        assert_eq!(v["next_offset"], json!(512));
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/big.bin&mode=hex&length=999999"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let data = v["data"].as_str().unwrap();
        assert_eq!(data.lines().count(), 256);
        assert!(data.starts_with("00000000  "));
        assert!(data.contains('|'));
        assert_eq!(v["next_offset"], json!(4096));

        // Strings: limit clamped to 200.
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/big.bin&mode=strings&limit=999999"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 200);
        assert_eq!(v["truncated"], json!(true));
        assert_eq!(items[0]["text"], json!("abc needle"));

        // Email mode on non-email file -> INVALID_ARGUMENT; unknown mode too.
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/hello.txt&mode=email"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/hello.txt&mode=bogus"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/file?volume_id={vid}&path=/nope.txt"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");

        // triage_findings / triage_latest before any triage -> NO_TRIAGE (409).
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/triage/findings?type=flags", tok, None).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(err_code(&v), "NO_TRIAGE");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/triage/latest", tok, None).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(err_code(&v), "NO_TRIAGE");

        // run_triage: top clamped to 10, never full arrays.
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/mcp/triage",
            tok,
            Some(json!({"quick": true, "top": 999})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(v.get("flags").is_none());
        assert!(v.get("deleted").is_none());
        assert!(v["counts"].get("flags").is_some());
        assert!(v["counts"].get("flag_candidates").is_some());
        assert!(v["counts"].get("deleted").is_some());
        let top = v["top"].as_object().unwrap();
        assert!(!top.is_empty());
        for (_, arr) in top {
            assert!(arr.as_array().unwrap().len() <= 10);
        }
        assert!(v["notes"].as_array().unwrap().len() <= 20);
        assert!(v.get("elapsed_ms").is_some());
        let (s, latest) = call(&ctx.app, "GET", "/api/mcp/triage/latest", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert!(latest["counts"].get("flags").is_some());
        for (_, arr) in latest["top"].as_object().unwrap() {
            assert!(arr.as_array().unwrap().len() <= 3);
        }
        let (s, v) = call(
            &ctx.app,
            "GET",
            "/api/mcp/triage/findings?type=flags&limit=999",
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["returned"].as_u64().unwrap() <= 100);
        assert!(v["items"].as_array().unwrap().iter().all(|f| {
            f["confidence"] == json!("high") || f["confidence"] == json!("candidate")
        }));
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/triage/findings?type=bad", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");

        // grep_raw: default no context, limit clamped max 100, context clamped 64.
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/mcp/grep",
            tok,
            Some(json!({"pattern": "needle", "limit": 1})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        assert_eq!(v["truncated"], json!(true));
        assert!(v["items"][0].get("context").is_none());
        assert!(v["items"][0]["offset"].is_u64());
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/mcp/grep",
            tok,
            Some(json!({"pattern": "needle", "limit": 999, "context_bytes": 999})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["returned"].as_u64().unwrap() <= 100);
        let ctx0 = v["items"][0]["context"].as_str().unwrap();
        assert!(!ctx0.is_empty());
        // "needle" (6) + at most 64 bytes each side.
        assert!(ctx0.len() <= 6 + 128, "context too long: {}", ctx0.len());
        assert!(v["items"].as_array().unwrap().iter().all(|h| {
            h["context"].as_str().map(|c| c.len() <= 6 + 128).unwrap_or(false)
        }));
        assert_eq!(v["timed_out"], json!(false));

        let many: Vec<String> = (0..17).map(|i| format!("p{i}")).collect();
        let (s, v) = call(&ctx.app, "POST", "/api/mcp/grep", tok, Some(json!({"patterns": many}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let long_pat = "x".repeat(129);
        let (s, v) = call(&ctx.app, "POST", "/api/mcp/grep", tok, Some(json!({"pattern": long_pat}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(&ctx.app, "POST", "/api/mcp/grep", tok, Some(json!({}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/mcp/grep",
            tok,
            Some(json!({"pattern": "needle", "volume_id": 99999})),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");

        // add_tag idempotent; add_note adds notes; list_annotations sees them.
        let (s, t1) = call(
            &ctx.app,
            "POST",
            "/api/tags",
            tok,
            Some(json!({"node_id": hello, "label": "keep"})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let (s, t2) = call(
            &ctx.app,
            "POST",
            "/api/tags",
            tok,
            Some(json!({"node_id": hello, "label": "keep"})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(t1["id"], t2["id"]);
        assert_eq!(t1["node_id"], json!(hello));
        assert_eq!(t1["label"], json!("keep"));
        let (s, v) = call(
            &ctx.app,
            "GET",
            &format!("/api/mcp/annotations?kind=tag&node_id={hello}"),
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        assert_eq!(v["items"][0]["label"], json!("keep"));

        let (s, n1) = call(
            &ctx.app,
            "POST",
            "/api/notes",
            tok,
            Some(json!({"node_id": hello, "body": "first note"})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(n1["node_id"], json!(hello));
        assert_eq!(n1["body"], json!("first note"));
        let (s, n2) = call(
            &ctx.app,
            "POST",
            "/api/notes",
            tok,
            Some(json!({"node_id": hello, "body": "second note"})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_ne!(n1["id"], n2["id"]);
        let (s, v) = call(
            &ctx.app,
            "GET",
            "/api/mcp/annotations?kind=note&q=second",
            tok,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(1));
        assert_eq!(v["items"][0]["body"], json!("second note"));
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/tags",
            tok,
            Some(json!({"node_id": 999999, "label": "x"})),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v.get("error").is_some());
        let (s, v) = call(
            &ctx.app,
            "POST",
            "/api/notes",
            tok,
            Some(json!({"node_id": 999999, "body": "x"})),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v.get("error").is_some());

        // Artifacts envelopes: deleted, carved cache missing, email, web.
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/artifacts?type=deleted", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["returned"], json!(0));
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/artifacts?type=carved", tok, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(err_code(&v), "NOT_FOUND");
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/artifacts?type=email", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["items"].is_array());
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/artifacts?type=web&subtype=history", tok, None).await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["items"].is_array());
        let (s, v) = call(&ctx.app, "GET", "/api/mcp/artifacts?type=bad", tok, None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(err_code(&v), "INVALID_ARGUMENT");

        check_evidence_unchanged(&ctx);
    }
}
