//! JSONL audit log in the case folder (`mcp_audit.jsonl`). Never records the
//! session token or passphrases; arguments are redacted and truncated.

use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

const MAX_ARG_VALUE: usize = 160;
const MAX_ARGS_TOTAL: usize = 1024;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn is_secret_key(k: &str) -> bool {
    let l = k.to_ascii_lowercase();
    ["token", "passphrase", "password", "secret", "key", "auth"]
        .iter()
        .any(|w| l.contains(w))
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Sanitized, size-bounded copy of tool arguments.
pub fn sanitize_args(args: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    let mut used = 2usize;
    let mut omitted = 0usize;
    for (k, v) in args {
        if out.len() >= 32 {
            omitted += 1;
            continue;
        }
        let clean: Value = if is_secret_key(k) {
            json!("[redacted]")
        } else {
            match v {
                Value::String(s) => json!(truncate(s, MAX_ARG_VALUE)),
                Value::Number(n) => Value::Number(n.clone()),
                Value::Bool(b) => Value::Bool(*b),
                Value::Null => Value::Null,
                other => json!(truncate(&other.to_string(), MAX_ARG_VALUE)),
            }
        };
        let key_cost = k.len() + clean.to_string().len() + 6;
        if used + key_cost > MAX_ARGS_TOTAL {
            omitted += 1;
            continue;
        }
        used += key_cost;
        out.insert(k.clone(), clean);
    }
    if omitted > 0 {
        out.insert("_omitted".into(), json!(omitted));
    }
    Value::Object(out)
}

pub fn audit_entry(
    tool: &str,
    args: &Map<String, Value>,
    result_bytes: usize,
    duration_ms: u64,
    status: &str,
    error_code: Option<&str>,
) -> Value {
    let mut m = Map::new();
    m.insert("ts".into(), json!(now_secs()));
    m.insert("tool".into(), json!(tool));
    m.insert("args".into(), sanitize_args(args));
    m.insert("result_bytes".into(), json!(result_bytes));
    m.insert("duration_ms".into(), json!(duration_ms));
    m.insert("status".into(), json!(status));
    if let Some(c) = error_code {
        m.insert("error_code".into(), json!(c));
    }
    Value::Object(m)
}

/// Append one audit line next to the case database. Failures are ignored so
/// auditing never breaks a tool call.
pub fn append(case_path: &Path, entry: &Value) {
    let dir = case_path.parent().unwrap_or_else(|| Path::new("."));
    let path = dir.join("mcp_audit.jsonl");
    let line = match serde_json::to_string(entry) {
        Ok(s) => format!("{s}\n"),
        Err(_) => return,
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn audit_path(case_path: &Path) -> std::path::PathBuf {
    case_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("mcp_audit.jsonl")
}
