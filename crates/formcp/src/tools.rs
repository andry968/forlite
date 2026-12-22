//! The 13 MCP tool definitions (11 read + 2 write) and their mapping to the
//! forlite server `mcp_api` endpoints.

use std::path::Path;
use std::time::Duration;

use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{json, Map, Value};

use crate::transport::{self, Client, ToolError, ActiveState, HEAVY_TIMEOUT, READ_TIMEOUT};

pub const TOOL_NAMES: &[&str] = &[
    "case_state",
    "get_overview",
    "list_tree",
    "search",
    "read_file",
    "timeline",
    "run_triage",
    "triage_findings",
    "grep_raw",
    "list_artifacts",
    "list_annotations",
    "add_tag",
    "add_note",
];

fn schema(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn annotations_read() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn annotations_add_tag() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(false)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn annotations_add_note() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(false)
        .destructive(false)
        .idempotent(false)
        .open_world(false)
}

pub fn definitions() -> Vec<Tool> {
    let ro = annotations_read;
    vec![
        Tool::new(
            "case_state",
            "Info about the open case: version, schema, counts, sources/volumes, LUKS lock, indexing, last triage timestamp.",
            schema(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "get_overview",
            "Compact overview: KPI totals, timeline histogram, file types, sizes, top files, triage summary, locked volumes.",
            schema(json!({
                "type": "object",
                "properties": {
                    "source_id": { "type": "integer", "description": "Optional source filter." }
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "list_tree",
            "List one folder in a volume (paged, ordered by name).",
            schema(json!({
                "type": "object",
                "properties": {
                    "volume_id": { "type": "integer" },
                    "path": { "type": "string", "default": "/" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string", "description": "Opaque cursor from next_cursor." }
                },
                "required": ["volume_id"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "search",
            "Search file names/paths and/or indexed text (FTS5), cross-source by default.",
            schema(json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string" },
                    "mode": { "type": "string", "enum": ["all", "name", "content"], "default": "all" },
                    "source_id": { "type": "integer" },
                    "volume_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string" }
                },
                "required": ["q"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "read_file",
            "Read bounded file content: text, hex dump, printable strings, or EML/MBOX messages.",
            schema(json!({
                "type": "object",
                "properties": {
                    "volume_id": { "type": "integer" },
                    "path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["text", "hex", "strings", "email"], "default": "text" },
                    "offset": { "type": "integer", "minimum": 0 },
                    "length": { "type": "integer", "description": "Text default 16384 (max 65536); hex default 512 (max 4096)." },
                    "limit": { "type": "integer", "description": "Strings default 50 (max 200); email default 20 (max 50)." }
                },
                "required": ["volume_id", "path"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "timeline",
            "Modified-time events (newest first), paged.",
            schema(json!({
                "type": "object",
                "properties": {
                    "from": { "type": "integer" },
                    "to": { "type": "integer" },
                    "source_id": { "type": "integer" },
                    "deleted": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string" }
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "run_triage",
            "Run triage and return counts plus only the top items per category.",
            schema(json!({
                "type": "object",
                "properties": {
                    "quick": { "type": "boolean", "default": true },
                    "source_id": { "type": "integer" },
                    "top": { "type": "integer", "minimum": 1, "maximum": 10, "default": 5 }
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "triage_findings",
            "Drill into the last triage report, paged by category.",
            schema(json!({
                "type": "object",
                "properties": {
                    "type": { "type": "string", "enum": ["flags", "suspicious", "mismatch", "encrypted", "interesting", "deleted"] },
                    "q": { "type": "string" },
                    "source_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string" }
                },
                "required": ["type"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "grep_raw",
            "Read-only raw byte scan of logical volumes with Aho-Corasick.",
            schema(json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "One pattern (max 128 bytes)." },
                    "patterns": { "type": "array", "items": { "type": "string" }, "maxItems": 16 },
                    "source_id": { "type": "integer" },
                    "volume_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
                    "context_bytes": { "type": "integer", "minimum": 0, "maximum": 64, "default": 0 }
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "list_artifacts",
            "List artifacts: email, web (subtype), deleted files, or cached carved files (paged).",
            schema(json!({
                "type": "object",
                "properties": {
                    "type": { "type": "string", "enum": ["email", "web", "deleted", "carved"] },
                    "subtype": { "type": "string", "description": "For web: history|downloads|bookmarks|search." },
                    "q": { "type": "string" },
                    "source_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string" }
                },
                "required": ["type"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "list_annotations",
            "List tags or analyst notes (paged).",
            schema(json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["tag", "note"] },
                    "q": { "type": "string" },
                    "node_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 },
                    "cursor": { "type": "string" }
                },
                "required": ["kind"],
                "additionalProperties": false
            })),
        )
        .with_annotations(ro()),
        Tool::new(
            "add_tag",
            "Add a tag to a node (idempotent; analyst metadata only).",
            schema(json!({
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "label": { "type": "string" }
                },
                "required": ["node_id", "label"],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations_add_tag()),
        Tool::new(
            "add_note",
            "Add an analyst note to a node (analyst metadata only).",
            schema(json!({
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "body": { "type": "string" }
                },
                "required": ["node_id", "body"],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations_add_note()),
    ]
}

pub fn is_known(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

// ---------------- argument helpers ----------------

fn arg_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ToolError::invalid(format!("`{key}` must be a string"))),
    }
}

fn arg_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| ToolError::invalid(format!("`{key}` must be an integer"))),
    }
}

fn arg_u64(args: &Map<String, Value>, key: &str) -> Result<Option<u64>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| ToolError::invalid(format!("`{key}` must be a non-negative integer"))),
    }
}

fn arg_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ToolError::invalid(format!("`{key}` must be a boolean"))),
    }
}

fn arg_str_list(args: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for it in items {
                let s = it
                    .as_str()
                    .ok_or_else(|| ToolError::invalid(format!("`{key}` must be an array of strings")))?;
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolError::invalid(format!("`{key}` must be an array of strings"))),
    }
}

fn require_i64(args: &Map<String, Value>, key: &str) -> Result<i64, ToolError> {
    arg_i64(args, key)?.ok_or_else(|| ToolError::invalid(format!("`{key}` is required")))
}

fn require_str(args: &Map<String, Value>, key: &str) -> Result<String, ToolError> {
    arg_str(args, key)?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::invalid(format!("`{key}` is required")))
}

fn push_str(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<String>) {
    if let Some(s) = v {
        q.push((key, s));
    }
}

fn push_i64(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<i64>) {
    if let Some(n) = v {
        q.push((key, n.to_string()));
    }
}

fn push_u64(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<u64>) {
    if let Some(n) = v {
        q.push((key, n.to_string()));
    }
}

fn push_bool(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<bool>) {
    if let Some(b) = v {
        q.push((key, b.to_string()));
    }
}

fn allowed_args(name: &str) -> &'static [&'static str] {
    match name {
        "case_state" => &[],
        "get_overview" => &["source_id"],
        "list_tree" => &["volume_id", "path", "limit", "cursor"],
        "search" => &["q", "mode", "source_id", "volume_id", "limit", "cursor"],
        "read_file" => &["volume_id", "path", "mode", "offset", "length", "limit"],
        "timeline" => &["from", "to", "source_id", "deleted", "limit", "cursor"],
        "run_triage" => &["quick", "source_id", "top"],
        "triage_findings" => &["type", "q", "source_id", "limit", "cursor"],
        "grep_raw" => &["pattern", "patterns", "source_id", "volume_id", "limit", "context_bytes"],
        "list_artifacts" => &["type", "subtype", "q", "source_id", "limit", "cursor"],
        "list_annotations" => &["kind", "q", "node_id", "limit", "cursor"],
        "add_tag" => &["node_id", "label"],
        "add_note" => &["node_id", "body"],
        _ => &[],
    }
}

fn validate_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    let allowed = allowed_args(name);
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolError::invalid(format!(
                "unknown argument `{key}` for tool `{name}`"
            )));
        }
    }
    Ok(())
}

/// Execute one tool call against the active case described by `state`.
pub async fn execute(
    name: &str,
    args: &Map<String, Value>,
    state: &ActiveState,
) -> Result<Value, ToolError> {
    validate_args(name, args)?;
    let client = Client::from_state(state);
    match name {
        "case_state" => client.get("/api/mcp/state", &[], READ_TIMEOUT).await,
        "get_overview" => {
            let mut q = Vec::new();
            push_i64(&mut q, "source_id", arg_i64(args, "source_id")?);
            client.get("/api/mcp/overview", &q, READ_TIMEOUT).await
        }
        "list_tree" => {
            let vid = require_i64(args, "volume_id")?;
            let mut q = vec![("volume_id", vid.to_string())];
            push_str(&mut q, "path", arg_str(args, "path")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/tree", &q, READ_TIMEOUT).await
        }
        "search" => {
            let query = require_str(args, "q")?;
            let mut q = vec![("q", query)];
            push_str(&mut q, "mode", arg_str(args, "mode")?);
            push_i64(&mut q, "source_id", arg_i64(args, "source_id")?);
            push_i64(&mut q, "volume_id", arg_i64(args, "volume_id")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/search", &q, READ_TIMEOUT).await
        }
        "read_file" => {
            let vid = require_i64(args, "volume_id")?;
            let path = require_str(args, "path")?;
            let mut q = vec![
                ("volume_id", vid.to_string()),
                ("path", path),
            ];
            push_str(&mut q, "mode", arg_str(args, "mode")?);
            push_u64(&mut q, "offset", arg_u64(args, "offset")?);
            push_u64(&mut q, "length", arg_u64(args, "length")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            client.get("/api/mcp/file", &q, READ_TIMEOUT).await
        }
        "timeline" => {
            let mut q = Vec::new();
            push_i64(&mut q, "from", arg_i64(args, "from")?);
            push_i64(&mut q, "to", arg_i64(args, "to")?);
            push_i64(&mut q, "source_id", arg_i64(args, "source_id")?);
            push_bool(&mut q, "deleted", arg_bool(args, "deleted")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/timeline", &q, READ_TIMEOUT).await
        }
        "run_triage" => {
            let mut body = Map::new();
            body.insert(
                "quick".into(),
                json!(arg_bool(args, "quick")?.unwrap_or(true)),
            );
            if let Some(sid) = arg_i64(args, "source_id")? {
                body.insert("source_id".into(), json!(sid));
            }
            if let Some(top) = arg_u64(args, "top")? {
                body.insert("top".into(), json!(top));
            }
            client
                .post("/api/mcp/triage", &Value::Object(body), HEAVY_TIMEOUT)
                .await
        }
        "triage_findings" => {
            let kind = require_str(args, "type")?;
            let mut q = vec![("type", kind)];
            push_str(&mut q, "q", arg_str(args, "q")?);
            push_i64(&mut q, "source_id", arg_i64(args, "source_id")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/triage/findings", &q, READ_TIMEOUT).await
        }
        "grep_raw" => {
            let mut body = Map::new();
            if let Some(p) = arg_str(args, "pattern")? {
                if !p.is_empty() {
                    body.insert("pattern".into(), json!(p));
                }
            }
            if let Some(ps) = arg_str_list(args, "patterns")? {
                if !ps.is_empty() {
                    body.insert("patterns".into(), json!(ps));
                }
            }
            if !body.contains_key("pattern") && !body.contains_key("patterns") {
                return Err(ToolError::invalid("`pattern` or `patterns` is required"));
            }
            if let Some(sid) = arg_i64(args, "source_id")? {
                body.insert("source_id".into(), json!(sid));
            }
            if let Some(vid) = arg_i64(args, "volume_id")? {
                body.insert("volume_id".into(), json!(vid));
            }
            if let Some(limit) = arg_u64(args, "limit")? {
                body.insert("limit".into(), json!(limit));
            }
            if let Some(ctx) = arg_u64(args, "context_bytes")? {
                body.insert("context_bytes".into(), json!(ctx));
            }
            client
                .post("/api/mcp/grep", &Value::Object(body), HEAVY_TIMEOUT)
                .await
        }
        "list_artifacts" => {
            let kind = require_str(args, "type")?;
            let mut q = vec![("type", kind)];
            push_str(&mut q, "subtype", arg_str(args, "subtype")?);
            push_str(&mut q, "q", arg_str(args, "q")?);
            push_i64(&mut q, "source_id", arg_i64(args, "source_id")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/artifacts", &q, READ_TIMEOUT).await
        }
        "list_annotations" => {
            let kind = require_str(args, "kind")?;
            let mut q = vec![("kind", kind)];
            push_str(&mut q, "q", arg_str(args, "q")?);
            push_i64(&mut q, "node_id", arg_i64(args, "node_id")?);
            push_u64(&mut q, "limit", arg_u64(args, "limit")?);
            push_str(&mut q, "cursor", arg_str(args, "cursor")?);
            client.get("/api/mcp/annotations", &q, READ_TIMEOUT).await
        }
        "add_tag" => {
            let node_id = require_i64(args, "node_id")?;
            let label = require_str(args, "label")?;
            client
                .post(
                    "/api/tags",
                    &json!({ "node_id": node_id, "label": label }),
                    READ_TIMEOUT,
                )
                .await
        }
        "add_note" => {
            let node_id = require_i64(args, "node_id")?;
            let body = require_str(args, "body")?;
            client
                .post(
                    "/api/notes",
                    &json!({ "node_id": node_id, "body": body }),
                    READ_TIMEOUT,
                )
                .await
        }
        other => Err(ToolError::invalid(format!("unknown tool `{other}`"))),
    }
}

/// Load the state file and run one tool; used by the real MCP server handler.
pub async fn call_with_state_file(
    name: &str,
    args: &Map<String, Value>,
    state_file: &Path,
) -> Result<(Value, ActiveState), ToolError> {
    let state = transport::load_state(state_file)?;
    let v = execute(name, args, &state).await?;
    Ok((v, state))
}

pub fn timeout_for(name: &str) -> Duration {
    match name {
        "run_triage" | "grep_raw" => HEAVY_TIMEOUT,
        _ => READ_TIMEOUT,
    }
}
