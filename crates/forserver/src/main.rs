//! Server HTTP lokal untuk forlite: API JSON + SPA statis.
//!
//! Keamanan: bind 127.0.0.1 saja, dan semua /api/* butuh token sesi
//! (header `x-forlite-token` atau query `?token=`). Ini mencegah halaman web
//! lain di browser melakukan DNS-rebinding dan membaca evidence.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, Request, State};
use axum::http::{header, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use clap::Parser;
use forcore::db::{Db, NodeRec};
use forcore::luks::CryptCtx;
use forcore::scan::{scan, ScanOpts};
use forcore::{ops, report, triage};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

#[derive(Parser, Clone)]
#[command(name = "forlite-server", version)]
struct Args {
    /// Path file case (.db)
    #[arg(long, env = "FORLITE_CASE", default_value = "case.db")]
    case: PathBuf,
    #[arg(long, default_value_t = 8765)]
    port: u16,
    /// Token sesi. Default: acak dari /dev/urandom.
    #[arg(long)]
    token: Option<String>,
    /// Jangan buka browser otomatis.
    #[arg(long)]
    no_open: bool,
}

#[derive(Clone)]
struct App {
    db: Arc<Mutex<Db>>,
    case_path: PathBuf,
    token: Arc<String>,
    events: broadcast::Sender<String>,
    /// Kunci LUKS per volume, hanya di memori (hilang saat server berhenti).
    keys: Arc<Mutex<HashMap<i64, Arc<CryptCtx>>>>,
}

struct ApiErr(anyhow::Error);

impl From<anyhow::Error> for ApiErr {
    fn from(e: anyhow::Error) -> Self {
        ApiErr(e)
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        let msg = format!("{:#}", self.0);
        (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
    }
}

fn random_token() -> String {
    let mut b = [0u8; 16];
    let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let db = Db::open(&args.case)?;
    let token = args.token.clone().unwrap_or_else(random_token);
    let (events, _) = broadcast::channel::<String>(64);
    let state = App {
        db: Arc::new(Mutex::new(db)),
        case_path: args.case.clone(),
        token: Arc::new(token),
        events,
        keys: Arc::new(Mutex::new(HashMap::new())),
    };

    let app = Router::new()
        .route("/api/state", get(api_state))
        .route("/api/sources", post(api_add_source))
        .route("/api/dir", get(api_dir))
        .route("/api/tree", get(api_tree))
        .route("/api/browse", get(api_browse))
        .route("/api/content", get(api_content))
        .route("/api/search", get(api_search))
        .route("/api/search-content", get(api_search_content))
        .route("/api/timeline", get(api_timeline))
        .route("/api/tags", get(api_tags).post(api_add_tag))
        .route("/api/tags/{id}", axum::routing::delete(api_del_tag))
        .route("/api/grep", post(api_grep))
        .route("/api/unlock", post(api_unlock))
        .route("/api/triage", post(api_triage))
        .route("/api/report", get(api_report))
        .route("/api/events", get(api_events))
        .layer(middleware::from_fn_with_state(state.clone(), auth_mw))
        .fallback(serve_asset)
        .with_state(state.clone());

    let addr = SocketAddr::from(([127, 0, 0, 1], args.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let url = format!("http://{addr}/?token={}", state.token);
    println!("forlite server");
    println!("  case : {}", args.case.display());
    println!("  buka : {url}");

    if !args.no_open {
        let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    }

    axum::serve(listener, app).await?;
    Ok(())
}

async fn auth_mw(State(st): State<App>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if path.starts_with("/api/") {
        let hdr_ok = req
            .headers()
            .get("x-forlite-token")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == st.token.as_str())
            .unwrap_or(false);
        let want = format!("token={}", *st.token);
        let query_ok = req
            .uri()
            .query()
            .map(|q| q.split('&').any(|p| p == want))
            .unwrap_or(false);
        if !hdr_ok && !query_ok {
            return (StatusCode::UNAUTHORIZED, "token tidak valid").into_response();
        }
    }
    next.run(req).await
}

fn node_json(n: &NodeRec) -> Value {
    json!({
        "id": n.id,
        "inode": n.inode,
        "name": n.name,
        "path": n.path,
        "kind": n.kind,
        "size": n.size,
        "mode": n.mode,
        "uid": n.uid,
        "gid": n.gid,
        "mtime": n.mtime,
        "deleted": n.deleted,
    })
}

async fn api_state(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let case = st.case_path.clone();
    let keys = st.keys.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let key_ids: Vec<i64> = keys.lock().unwrap().keys().copied().collect();
        let mut sources = Vec::new();
        for s in d.sources()? {
            let mut vols = Vec::new();
            for vol in d.volumes(s.id)? {
                let stt = d.stats(vol.id)?;
                let luks = vol.luks_meta();
                let luks_locked = vol.fs_type == "luks";
                vols.push(json!({
                    "id": vol.id,
                    "idx": vol.idx,
                    "offset": vol.offset,
                    "length": vol.length,
                    "fs_type": vol.fs_type,
                    "label": vol.label,
                    "name": vol.name,
                    "luks": luks,
                    "luks_locked": luks_locked,
                    "key_in_memory": key_ids.contains(&vol.id),
                    "stats": {
                        "total": stt.total, "dirs": stt.dirs, "files": stt.files,
                        "deleted": stt.deleted, "bytes": stt.bytes
                    }
                }));
            }
            sources.push(json!({
                "id": s.id,
                "path": s.path,
                "format": s.format,
                "size": s.size,
                "state": s.state,
                "error": s.error,
                "volumes": vols,
            }));
        }
        Ok(json!({
            "case": case.to_string_lossy(),
            "sources": sources,
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddReq {
    path: String,
    /// Opsional: passphrase LUKS untuk langsung unlock saat add.
    passphrase: Option<String>,
}

async fn api_add_source(
    State(st): State<App>,
    Json(req): Json<AddReq>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let case = st.case_path.clone();
    let keys = st.keys.clone();
    let path = req.path.clone();
    let _ = st
        .events
        .send(json!({"type": "source", "state": "starting", "path": path}).to_string());
    let events = st.events.clone();
    let path_for_err = req.path.clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let mut d = db.lock().unwrap();
        let opts = ops::AddOpts {
            passphrase: req.passphrase.filter(|p| !p.is_empty()),
        };
        let s = ops::add_source_opts(&mut d, Path::new(&req.path), &case, &opts)?;
        if !s.unlocked.is_empty() {
            let mut k = keys.lock().unwrap();
            for (vid, ctx) in &s.unlocked {
                k.insert(*vid, ctx.clone());
            }
        }
        Ok(json!({
            "source_id": s.source_id,
            "entries": s.entries,
            "logs": s.logs,
            "unlocked": s.unlocked.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        }))
    })
    .await;
    match res {
        Ok(Ok(summary)) => {
            let _ = events.send(
                json!({"type": "source", "state": "ready", "source_id": summary["source_id"]})
                    .to_string(),
            );
            Ok(Json(summary))
        }
        Ok(Err(e)) => {
            let _ = events.send(
                json!({"type": "source", "state": "error", "path": path_for_err, "error": format!("{e:#}")})
                    .to_string(),
            );
            Err(ApiErr(e))
        }
        Err(e) => Err(ApiErr(e.into())),
    }
}

async fn api_events(
    State(st): State<App>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let rx = st.events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(text) => Some(Ok(Event::default().event("change").data(text))),
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn serve_asset(uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let path = if raw.is_empty() { "index.html" } else { raw };
    if let Some(&(_, bytes, mime)) = assets::ASSETS.iter().find(|(n, _, _)| *n == path) {
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache)],
            bytes,
        )
            .into_response();
    }
    if !path.contains('.') {
        if let Some(&(_, bytes, mime)) = assets::ASSETS.iter().find(|(n, _, _)| *n == "index.html")
        {
            return (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                bytes,
            )
                .into_response();
        }
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

#[derive(Deserialize)]
struct DirQuery {
    volume_id: i64,
    #[serde(default = "root_path")]
    path: String,
    limit: Option<usize>,
    deleted: Option<bool>,
}

fn root_path() -> String {
    "/".to_string()
}

async fn api_dir(State(st): State<App>, Query(q): Query<DirQuery>) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let nodes = d.list_dir(q.volume_id, &q.path, q.limit.unwrap_or(500), q.deleted)?;
        Ok(json!({ "path": q.path, "nodes": nodes.iter().map(node_json).collect::<Vec<_>>() }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TreeQuery {
    volume_id: i64,
}

/// Semua node satu volume sekaligus untuk tampilan tree di UI (bukan lazy
/// per-direktori), supaya seluruh struktur langsung terlihat tanpa klik.
async fn api_tree(
    State(st): State<App>,
    Query(q): Query<TreeQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let nodes = d.nodes_for_volume(q.volume_id)?;
        Ok(json!({
            "nodes": nodes.iter().map(node_json).collect::<Vec<_>>(),
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct BrowseQuery {
    path: Option<String>,
}

fn browse_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn is_image_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    const EXTS: &[&str] = &[
        ".img", ".dd", ".raw", ".bin", ".vmdk", ".vdi", ".e01", ".ex01", ".l01", ".qcow2",
        ".vhdx", ".vhd", ".iso", ".dmg", ".lvm", ".001", ".aff", ".ad1",
    ];
    EXTS.iter().any(|e| l.ends_with(e))
}

/// Dialog browse path GUI: daftar direktori/file di filesystem lokal server
/// (tetap di belakang token sesi + bind 127.0.0.1).
async fn api_browse(Query(q): Query<BrowseQuery>) -> Result<Json<Value>, ApiErr> {
    let raw = q.path.unwrap_or_default().trim().to_string();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let home = browse_home();
        let mut p = if raw.is_empty() {
            home.clone()
        } else if raw == "~" {
            home.clone()
        } else if let Some(rest) = raw.strip_prefix("~/") {
            home.join(rest)
        } else {
            PathBuf::from(&raw)
        };
        if p.is_relative() {
            p = std::env::current_dir()?.join(p);
        }
        let meta = std::fs::metadata(&p)
            .map_err(|e| anyhow::anyhow!("tidak bisa mengakses `{}`: {e}", p.display()))?;
        if meta.is_file() {
            // Kalau user mengetik path file, buka direktori induknya.
            p = p
                .parent()
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("path file tidak punya direktori induk"))?;
        } else if !meta.is_dir() {
            anyhow::bail!("`{}` bukan direktori atau file biasa", p.display());
        }
        let dir = std::fs::canonicalize(&p).unwrap_or(p);

        let mut rows: Vec<(bool, bool, bool, String, PathBuf, u64, bool)> = Vec::new();
        let rd = std::fs::read_dir(&dir)
            .map_err(|e| anyhow::anyhow!("tidak bisa membaca `{}`: {e}", dir.display()))?;
        let mut truncated = false;
        for e in rd {
            let Ok(e) = e else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            let meta = match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = meta.is_dir();
            let symlink = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            let image = !is_dir && is_image_name(&name);
            let hidden = name.starts_with('.');
            if rows.len() >= 5000 {
                truncated = true;
                break;
            }
            rows.push((
                is_dir,
                image,
                hidden,
                name,
                path,
                if is_dir { 0 } else { meta.len() },
                symlink,
            ));
        }
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.to_lowercase().cmp(&b.3.to_lowercase()))
        });

        let mut shortcuts: Vec<Value> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut push_sc = |name: &str, path: PathBuf| {
            if !path.is_dir() {
                return;
            }
            let ps = path.to_string_lossy().to_string();
            if seen.contains(&ps) {
                return;
            }
            seen.push(ps.clone());
            shortcuts.push(json!({ "name": name, "path": ps }));
        };
        push_sc("Home", home);
        push_sc("Root /", PathBuf::from("/"));
        push_sc("/tmp", PathBuf::from("/tmp"));
        push_sc("/mnt", PathBuf::from("/mnt"));
        push_sc("/media", PathBuf::from("/media"));
        push_sc("/run/media", PathBuf::from("/run/media"));
        if let Ok(cwd) = std::env::current_dir() {
            push_sc("Folder kerja", cwd);
        }

        let entries: Vec<Value> = rows
            .iter()
            .map(|(is_dir, image, hidden, name, path, size, symlink)| {
                json!({
                    "name": name,
                    "path": path.to_string_lossy(),
                    "is_dir": is_dir,
                    "is_image": image,
                    "hidden": hidden,
                    "size": size,
                    "symlink": symlink,
                })
            })
            .collect();
        Ok(json!({
            "path": dir.to_string_lossy(),
            "parent": dir.parent().map(|p| p.to_string_lossy().to_string()),
            "shortcuts": shortcuts,
            "entries": entries,
            "truncated": truncated,
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ContentQuery {
    volume_id: i64,
    path: String,
    limit: Option<usize>,
}

fn looks_text(b: &[u8]) -> bool {
    if b.is_empty() {
        return true;
    }
    let head = &b[..b.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    let printable = head
        .iter()
        .filter(|&&c| c == b'\n' || c == b'\r' || c == b'\t' || (0x20..0x7f).contains(&c))
        .count();
    printable * 100 / head.len() >= 85
}

async fn api_content(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let keys = st.keys.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let (node, src_rec, vol_rec, tags) = {
            let d = db.lock().unwrap();
            let node = d
                .find_path(q.volume_id, &q.path)?
                .ok_or_else(|| anyhow::anyhow!("path tidak ditemukan"))?;
            let vol = d
                .volume_by_id(q.volume_id)?
                .ok_or_else(|| anyhow::anyhow!("volume tidak ditemukan"))?;
            let src = d
                .source_by_id(vol.source_id)?
                .ok_or_else(|| anyhow::anyhow!("source tidak ditemukan"))?;
            let tags: Vec<Value> = d.tags_for_node(node.id)?.iter().map(tag_json).collect();
            (node, src, vol, tags)
        };

        let key = keys.lock().unwrap().get(&q.volume_id).cloned();
        let limit = q.limit.unwrap_or(256 * 1024).min(1024 * 1024);
        let bytes = ops::read_node_head_key(&src_rec, &vol_rec, &node, limit, key.as_ref())?;
        let total = node.size.max(0) as usize;
        let truncated = total > bytes.len();
        let textual = looks_text(&bytes);
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(json!({
            "node": node_json(&node),
            "tags": tags,
            "preview": if textual { "text" } else { "hex" },
            "bytes_returned": bytes.len(),
            "truncated": truncated,
            "data_base64": data,
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    volume_id: Option<i64>,
    all: Option<bool>,
    limit: Option<usize>,
}

async fn api_search(
    State(st): State<App>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let mut out = Vec::new();
        let limit = q.limit.unwrap_or(200);
        for s in d.sources()? {
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                } else if q.all != Some(true) {
                    continue;
                }
                for n in d.search_paths(vol.id, &q.q, limit)? {
                    let mut j = node_json(&n);
                    j["volume_id"] = json!(vol.id);
                    j["source_id"] = json!(s.id);
                    out.push(j);
                }
            }
        }
        Ok(json!({ "results": out }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SearchContentQuery {
    q: String,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    limit: Option<usize>,
}

async fn api_search_content(
    State(st): State<App>,
    Query(q): Query<SearchContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let limit = q.limit.unwrap_or(100).min(1000);
        let fq = forcore::db::fts_query(&q.q);
        if fq.trim().is_empty() {
            return Ok(json!({ "results": [] }));
        }
        let mut out = Vec::new();
        for s in d.sources()? {
            if let Some(sid) = q.source_id {
                if s.id != sid {
                    continue;
                }
            }
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                if out.len() >= limit {
                    break;
                }
                let remaining = limit - out.len();
                let hits = match d.search_content(Some(vol.id), &fq, remaining) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                for h in hits {
                    let mut j = node_json(&h.node);
                    j["volume_id"] = json!(vol.id);
                    j["source_id"] = json!(s.id);
                    j["snippet"] = json!(h.snippet);
                    out.push(j);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(json!({ "results": out }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TimelineQuery {
    from: Option<i64>,
    to: Option<i64>,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    dirs: Option<bool>,
    deleted: Option<bool>,
    limit: Option<usize>,
}

async fn api_timeline(
    State(st): State<App>,
    Query(q): Query<TimelineQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let limit = q.limit.unwrap_or(300).min(5000);
        let from = q.from.unwrap_or(0);
        let to = q.to.unwrap_or(i64::MAX / 2);
        let mut rows: Vec<forcore::db::TimelineRow> = Vec::new();
        for s in d.sources()? {
            if let Some(sid) = q.source_id {
                if s.id != sid {
                    continue;
                }
            }
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                if let Ok(mut r) = d.timeline(
                    Some(vol.id),
                    from,
                    to,
                    q.dirs.unwrap_or(false),
                    q.deleted.unwrap_or(false),
                    limit,
                ) {
                    rows.append(&mut r);
                }
            }
        }
        rows.sort_by(|a, b| b.mtime.cmp(&a.mtime).then(b.id.cmp(&a.id)));
        rows.truncate(limit);
        let items: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "node_id": r.id,
                    "volume_id": r.volume_id,
                    "source_id": r.source_id,
                    "inode": r.inode,
                    "name": r.name,
                    "path": r.path,
                    "kind": r.kind,
                    "size": r.size,
                    "mode": r.mode,
                    "uid": r.uid,
                    "gid": r.gid,
                    "atime": r.atime,
                    "mtime": r.mtime,
                    "ctime": r.ctime,
                    "crtime": r.crtime,
                    "deleted": r.deleted,
                })
            })
            .collect();
        Ok(json!({ "events": items }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

fn tag_json(t: &forcore::db::TagView) -> Value {
    json!({
        "id": t.id,
        "node_id": t.node_id,
        "label": t.label,
        "created_at": t.created_at,
        "path": t.path,
        "name": t.name,
        "volume_id": t.volume_id,
        "source_id": t.source_id,
        "deleted": t.deleted,
    })
}

#[derive(Deserialize)]
struct TagsQuery {
    node_id: Option<i64>,
    label: Option<String>,
}

async fn api_tags(
    State(st): State<App>,
    Query(q): Query<TagsQuery>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let tags = match (q.node_id, &q.label) {
            (Some(nid), _) => d.tags_for_node(nid)?,
            (None, Some(l)) => d.nodes_by_tag(l, 1000)?,
            (None, None) => d.all_tags()?,
        };
        Ok(json!({ "tags": tags.iter().map(tag_json).collect::<Vec<_>>() }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddTagReq {
    node_id: i64,
    label: String,
}

async fn api_add_tag(
    State(st): State<App>,
    Json(req): Json<AddTagReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.label.trim().is_empty() {
        return Err(ApiErr(anyhow::anyhow!("label kosong")));
    }
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let id = d.add_tag(req.node_id, &req.label)?;
        Ok(json!({ "id": id, "node_id": req.node_id, "label": req.label.trim() }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

async fn api_del_tag(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let d = db.lock().unwrap();
        let n = d.remove_tag_by_id(id)?;
        Ok(json!({ "removed": n }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct GrepReq {
    #[serde(default)]
    patterns: Vec<String>,
    pattern: Option<String>,
    volume_id: Option<i64>,
    all: Option<bool>,
    max: Option<usize>,
}

async fn api_grep(State(st): State<App>, Json(req): Json<GrepReq>) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let (targets, pats): (Vec<String>, Vec<String>) = {
            let d = db.lock().unwrap();
            let mut targets = Vec::new();
            for s in d.sources()? {
                if let Some(vid) = req.volume_id {
                    if d.volumes(s.id)?.iter().any(|v| v.id == vid) {
                        targets.push((s.id, s.work().to_string()));
                    }
                } else if req.all == Some(true) {
                    targets.push((s.id, s.work().to_string()));
                }
            }
            let mut pats = req.patterns.clone();
            if let Some(p) = &req.pattern {
                if !p.trim().is_empty() {
                    pats.push(p.clone());
                }
            }
            (targets.into_iter().map(|(_, w)| w).collect(), pats)
        };
        if pats.is_empty() {
            anyhow::bail!("pola kosong");
        }
        let pats: Vec<Vec<u8>> = pats.iter().map(|p| p.as_bytes().to_vec()).collect();
        let opts = ScanOpts {
            max_hits: req.max.unwrap_or(200),
            ..Default::default()
        };
        let mut out = Vec::new();
        for w in targets {
            let r = scan(Path::new(&w), &pats, &opts)?;
            out.push(json!({
                "work_path": w,
                "bytes": r.bytes,
                "elapsed_ms": r.elapsed_ms,
                "mb_per_s": r.mb_per_s(),
                "truncated": r.truncated,
                "hits": r.hits.iter().map(|h| json!({
                    "offset": h.offset,
                    "pattern": h.pattern,
                    "pattern_text": pats[h.pattern].iter().map(|&b| b as char).collect::<String>(),
                    "context": h.context,
                })).collect::<Vec<_>>(),
            }));
        }
        Ok(json!({ "sources": out }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct UnlockReq {
    volume_id: i64,
    passphrase: String,
}

async fn api_unlock(
    State(st): State<App>,
    Json(req): Json<UnlockReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.passphrase.is_empty() {
        return Err(ApiErr(anyhow::anyhow!("passphrase kosong")));
    }
    let db = st.db.clone();
    let keys = st.keys.clone();
    let events = st.events.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let mut d = db.lock().unwrap();
        let u = ops::unlock_volume(&mut d, req.volume_id, &req.passphrase)?;
        keys.lock().unwrap().insert(u.volume_id, u.ctx.clone());
        Ok(json!({
            "volume_id": u.volume_id,
            "fs_type": u.fs_type,
            "label": u.label,
            "entries": u.entries,
            "logs": u.logs,
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    let _ = events
        .send(json!({"type": "unlock", "volume_id": req.volume_id, "state": "ready"}).to_string());
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TriageReq {
    source_id: Option<i64>,
    #[serde(default)]
    quick: bool,
}

async fn api_triage(
    State(st): State<App>,
    Json(req): Json<TriageReq>,
) -> Result<Json<Value>, ApiErr> {
    let db = st.db.clone();
    let keys = st.keys.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let key_map = keys.lock().unwrap().clone();
        let d = db.lock().unwrap();
        let opts = triage::TriageOpts {
            source_id: req.source_id,
            quick: req.quick,
            passphrase: None,
            keys: key_map,
        };
        let rep = triage::run(&d, &opts)?;
        Ok(serde_json::to_value(&rep)?)
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ReportQuery {
    format: Option<String>,
    quick: Option<bool>,
    source_id: Option<i64>,
}

async fn api_report(
    State(st): State<App>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, ApiErr> {
    let db = st.db.clone();
    let keys = st.keys.clone();
    let case = st.case_path.clone();
    let format = q.format.unwrap_or_else(|| "md".into()).to_ascii_lowercase();
    let body = tokio::task::spawn_blocking(move || -> anyhow::Result<(String, String)> {
        let key_map = keys.lock().unwrap().clone();
        let d = db.lock().unwrap();
        let tr = triage::run(
            &d,
            &triage::TriageOpts {
                source_id: q.source_id,
                quick: q.quick.unwrap_or(false),
                passphrase: None,
                keys: key_map,
            },
        )?;
        let rep = report::build(&d, tr, &case)?;
        match format.as_str() {
            "md" | "markdown" => Ok((
                report::render_markdown(&rep),
                "text/markdown; charset=utf-8".into(),
            )),
            "html" | "htm" => Ok((report::render_html(&rep), "text/html; charset=utf-8".into())),
            "json" => Ok((
                report::render_json(&rep)?,
                "application/json; charset=utf-8".into(),
            )),
            other => anyhow::bail!("format `{other}` tidak dikenal (pakai md|html|json)"),
        }
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok((
        [
            (header::CONTENT_TYPE, body.1),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body.0,
    )
        .into_response())
}
