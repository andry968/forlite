//! Runtime state loader (`~/.forlite/active.json`) and token-authenticated
//! loopback HTTP client used by `forlite-mcp`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
pub const HEAVY_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct ToolError {
    pub code: String,
    pub message: String,
}

impl ToolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("NOT_FOUND", message)
    }
    pub fn backend(message: impl Into<String>) -> Self {
        Self::new("BACKEND_ERROR", message)
    }
    pub fn error_json(&self) -> Value {
        json!({
            "error": {
                "code": self.code,
                "message": self.message,
            }
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveState {
    pub schema_version: u32,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub case_id: String,
    pub case_path: String,
    pub opened_at: i64,
    pub updated_at: i64,
}

/// Resolve the state file: explicit CLI flag > `FORLITE_STATE_FILE` env >
/// `~/.forlite/active.json` (Unix) / `%LOCALAPPDATA%\forlite\active.json` (Windows).
pub fn state_file_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(p) = std::env::var("FORLITE_STATE_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    crate::paths::default_state_file()
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

#[cfg(not(windows))]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if Path::new("/proc").is_dir() {
        Path::new(&format!("/proc/{pid}")).exists()
    } else {
        // Best effort on non-proc platforms: assume alive when it cannot be checked.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
    }
}

/// Load and validate the runtime state file. Reads the file fresh on every
/// call (no caching). Invalid/stale state never falls back to another case.
pub fn load_state(path: &Path) -> Result<ActiveState, ToolError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ToolError::new(
                "NO_ACTIVE_CASE",
                "no active case (state file not found)",
            ))
        }
        Err(e) => {
            return Err(ToolError::backend(format!(
                "cannot read state file: {e}"
            )))
        }
    };
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| ToolError::new("STALE_STATE", "state file is invalid JSON"))?;
    if v.get("schema_version").and_then(Value::as_u64)
        != Some(STATE_SCHEMA_VERSION as u64)
    {
        return Err(ToolError::new(
            "STALE_STATE",
            "state file has an unsupported schema_version",
        ));
    }
    let port = v
        .get("port")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0 && *p <= u16::MAX as u64)
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `port` is invalid"))?;
    let token = v
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `token` is invalid"))?;
    let pid = v
        .get("pid")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0 && *p <= u32::MAX as u64)
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `pid` is invalid"))?;
    let case_id = v
        .get("case_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `case_id` is invalid"))?;
    let case_path = v
        .get("case_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::new("STALE_STATE", "state file field `case_path` is invalid")
        })?;
    let opened_at = v
        .get("opened_at")
        .and_then(Value::as_i64)
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `opened_at` is invalid"))?;
    let updated_at = v
        .get("updated_at")
        .and_then(Value::as_i64)
        .ok_or_else(|| ToolError::new("STALE_STATE", "state file field `updated_at` is invalid"))?;
    let cp = Path::new(case_path);
    if !cp.is_absolute() {
        return Err(ToolError::new(
            "STALE_STATE",
            "state file `case_path` is not absolute",
        ));
    }
    if !cp.is_file() {
        return Err(ToolError::new(
            "STALE_STATE",
            "case file referenced by state does not exist",
        ));
    }
    if !pid_alive(pid as u32) {
        return Err(ToolError::new(
            "STALE_STATE",
            "server process from state file is not running",
        ));
    }
    Ok(ActiveState {
        schema_version: STATE_SCHEMA_VERSION,
        port: port as u16,
        token: token.to_string(),
        pid: pid as u32,
        case_id: case_id.to_string(),
        case_path: case_path.to_string(),
        opened_at,
        updated_at,
    })
}

pub struct Client {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Client {
    pub fn from_state(st: &ActiveState) -> Self {
        Self {
            base: format!("http://127.0.0.1:{}", st.port),
            token: st.token.clone(),
            http: reqwest::Client::builder()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub async fn get(
        &self,
        path: &str,
        query: &[(&str, String)],
        timeout: Duration,
    ) -> Result<Value, ToolError> {
        let url = format!("{}{}", self.base, path);
        let mut req = self
            .http
            .get(url)
            .header("x-forlite-token", &self.token)
            .timeout(timeout);
        if !query.is_empty() {
            req = req.query(query);
        }
        self.finish(req.send().await).await
    }

    pub async fn post(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<Value, ToolError> {
        let url = format!("{}{}", self.base, path);
        let req = self
            .http
            .post(url)
            .header("x-forlite-token", &self.token)
            .timeout(timeout)
            .json(body);
        self.finish(req.send().await).await
    }

    async fn finish(
        &self,
        res: Result<reqwest::Response, reqwest::Error>,
    ) -> Result<Value, ToolError> {
        let resp = match res {
            Ok(r) => r,
            Err(e) => {
                if e.is_timeout() {
                    return Err(ToolError::new("TIMEOUT", "request timed out"));
                }
                return Err(ToolError::backend(format!(
                    "cannot reach forlite server: {}",
                    shorten_error(&e)
                )));
            }
        };
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(json!({}));
            }
            return serde_json::from_str(&text)
                .map_err(|_| ToolError::backend("server returned invalid JSON"));
        }
        let parsed: Option<Value> = serde_json::from_str(&text).ok();
        if let Some(v) = parsed {
            if let (Some(code), Some(msg)) = (
                v.get("code").and_then(Value::as_str),
                v.get("message").and_then(Value::as_str),
            ) {
                return Err(ToolError::new(code, msg));
            }
            if let Some(msg) = v.get("error").and_then(Value::as_str) {
                let mut code = match status.as_u16() {
                    401 => "UNAUTHENTICATED",
                    404 => "NOT_FOUND",
                    400 => "INVALID_ARGUMENT",
                    408 | 504 => "TIMEOUT",
                    _ => "BACKEND_ERROR",
                };
                if code == "INVALID_ARGUMENT"
                    && msg.to_ascii_lowercase().contains("not found")
                {
                    code = "NOT_FOUND";
                }
                return Err(ToolError::new(code, short_message(msg)));
            }
        }
        let code = match status.as_u16() {
            401 => "UNAUTHENTICATED",
            404 => "NOT_FOUND",
            400 => "INVALID_ARGUMENT",
            408 | 504 => "TIMEOUT",
            _ => "BACKEND_ERROR",
        };
        Err(ToolError::new(
            code,
            format!("HTTP {} from forlite server", status.as_u16()),
        ))
    }
}

fn shorten_error(e: &reqwest::Error) -> String {
    let s = e.to_string();
    short_message(&s)
}

fn short_message(s: &str) -> String {
    let one = s.lines().next().unwrap_or(s).trim();
    if one.len() > 160 {
        format!("{}…", &one[..160.min(one.len())])
    } else {
        one.to_string()
    }
}
