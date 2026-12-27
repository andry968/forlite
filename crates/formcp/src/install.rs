//! Harness detection + idempotent config merge/disconnect (with backup and
//! atomic write). Only the `forlite` entry is written or removed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{json, Value};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    JsonMcpServers,
    JsonOpencode,
    TomlCodex,
    YamlHermes,
}

#[derive(Debug, Clone)]
struct HarnessDef {
    id: &'static str,
    name: &'static str,
    format: Format,
    config_path: PathBuf,
    binaries: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize)]
pub struct HarnessInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub connected: bool,
    pub config_path: String,
    pub format: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigSnippet {
    pub label: String,
    pub language: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub harness: String,
    pub name: String,
    pub path: String,
    pub changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn home_dir() -> PathBuf {
    crate::paths::home_dir()
}

pub fn harness_ids() -> Vec<&'static str> {
    vec![
        "claude-code",
        "claude-desktop",
        "cursor",
        "codex",
        "opencode",
        "hermes-agent",
        "pi",
    ]
}

fn claude_desktop_path(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude/claude_desktop_config.json")
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Claude")
            .join("claude_desktop_config.json")
    } else {
        home.join(".config/Claude/claude_desktop_config.json")
    }
}

fn defs(home: &Path) -> Vec<HarnessDef> {
    vec![
        HarnessDef {
            id: "claude-code",
            name: "Claude Code",
            format: Format::JsonMcpServers,
            config_path: home.join(".claude.json"),
            binaries: &["claude"],
        },
        HarnessDef {
            id: "claude-desktop",
            name: "Claude Desktop",
            format: Format::JsonMcpServers,
            config_path: claude_desktop_path(home),
            binaries: &["claude-desktop", "claude"],
        },
        HarnessDef {
            id: "cursor",
            name: "Cursor",
            format: Format::JsonMcpServers,
            config_path: home.join(".cursor/mcp.json"),
            binaries: &["cursor", "cursor-agent"],
        },
        HarnessDef {
            id: "codex",
            name: "Codex",
            format: Format::TomlCodex,
            config_path: home.join(".codex/config.toml"),
            binaries: &["codex"],
        },
        HarnessDef {
            id: "opencode",
            name: "OpenCode",
            format: Format::JsonOpencode,
            config_path: home.join(".config/opencode/opencode.json"),
            binaries: &["opencode"],
        },
        HarnessDef {
            id: "hermes-agent",
            name: "hermes-agent",
            format: Format::YamlHermes,
            config_path: home.join(".hermes/config.yaml"),
            binaries: &["hermes", "hermes-agent"],
        },
        HarnessDef {
            id: "pi",
            name: "pi",
            format: Format::JsonMcpServers,
            config_path: home.join(".pi/agent/mcp.json"),
            binaries: &["pi"],
        },
    ]
}

fn format_name(f: Format) -> &'static str {
    match f {
        Format::JsonMcpServers => "json",
        Format::JsonOpencode => "json",
        Format::TomlCodex => "toml",
        Format::YamlHermes => "yaml",
    }
}

fn binary_in_path(bins: &[&str]) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path) {
        for b in bins {
            let p = dir.join(b);
            if p.is_file() {
                return true;
            }
            if cfg!(windows) {
                for ext in ["exe", "cmd", "bat", "com"] {
                    if dir.join(format!("{b}.{ext}")).is_file() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn installed(def: &HarnessDef) -> bool {
    if def.config_path.is_file() {
        return true;
    }
    if let Some(parent) = def.config_path.parent() {
        if parent.is_dir() {
            return true;
        }
    }
    binary_in_path(def.binaries)
}

fn has_forlite(def: &HarnessDef, text: &str) -> bool {
    match def.format {
        Format::JsonMcpServers => {
            let Ok(v) = serde_json::from_str::<Value>(text) else {
                return false;
            };
            v.get("mcpServers")
                .and_then(|s| s.get("forlite"))
                .is_some()
        }
        Format::JsonOpencode => {
            let Ok(v) = serde_json::from_str::<Value>(text) else {
                return false;
            };
            v.get("mcp").and_then(|s| s.get("forlite")).is_some()
        }
        Format::TomlCodex => toml_has_forlite(text),
        Format::YamlHermes => yaml_has_forlite(text),
    }
}

fn connected(def: &HarnessDef) -> bool {
    std::fs::read_to_string(&def.config_path)
        .map(|t| has_forlite(def, &t))
        .unwrap_or(false)
}

/// Detect all known harnesses: installed (config or binary present) and whether
/// the `forlite` entry is already configured.
pub fn detect(home: &Path) -> Vec<HarnessInfo> {
    defs(home)
        .into_iter()
        .map(|d| HarnessInfo {
            id: d.id.to_string(),
            name: d.name.to_string(),
            installed: installed(&d),
            connected: connected(&d),
            config_path: d.config_path.to_string_lossy().to_string(),
            format: format_name(d.format).to_string(),
        })
        .collect()
}

fn def_by_id(home: &Path, id: &str) -> Option<HarnessDef> {
    defs(home).into_iter().find(|d| d.id == id)
}

// ---------------- entries ----------------

/// Resolve the `forlite-mcp` executable to write into harness configs.
///
/// A bare `forlite-mcp` fails with `NotFound: ChildProcess.spawn` when the
/// binary is not on PATH (the usual case when running from the build tree).
/// Prefer an explicit override, then the running binary itself / a sibling
/// `forlite-mcp` next to this executable, and only fall back to the bare name.
pub fn mcp_bin() -> String {
    if let Some(v) = std::env::var_os("FORLITE_MCP_BIN") {
        let s = v.to_string_lossy().trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let name = exe.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let bin_name = if cfg!(windows) { "forlite-mcp.exe" } else { "forlite-mcp" };
        if name == bin_name {
            return exe.to_string_lossy().to_string();
        }
        if let Some(dir) = exe.parent() {
            let cand = dir.join(bin_name);
            if cand.is_file() {
                return cand.to_string_lossy().to_string();
            }
        }
    }
    let fallback = if cfg!(windows) {
        "forlite-mcp.exe"
    } else {
        "forlite-mcp"
    };
    if binary_in_path(&["forlite-mcp"]) {
        return fallback.to_string();
    }
    fallback.to_string()
}

fn json_mcp_entry(state_file: &str) -> Value {
    json!({
        "command": mcp_bin(),
        "args": [],
        "env": { "FORLITE_STATE_FILE": state_file }
    })
}

fn opencode_entry(state_file: &str) -> Value {
    json!({
        "type": "local",
        "command": [mcp_bin()],
        "enabled": true,
        "environment": { "FORLITE_STATE_FILE": state_file }
    })
}

fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn codex_block(state_file: &str) -> String {
    format!(
        "[mcp_servers.forlite]\ncommand = \"{}\"\nargs = []\nenv = {{ FORLITE_STATE_FILE = \"{}\" }}\n",
        toml_escape(&mcp_bin()),
        toml_escape(state_file)
    )
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn hermes_block(state_file: &str) -> String {
    format!(
        "  forlite:\n    command: \"{}\"\n    args: []\n    env:\n      FORLITE_STATE_FILE: \"{}\"\n    enabled: true\n",
        yaml_escape(&mcp_bin()),
        yaml_escape(state_file)
    )
}

// ---------------- JSON merge ----------------

fn json_merge(
    existing: Option<&str>,
    format: Format,
    state_file: &str,
    connect: bool,
) -> Result<Option<String>, String> {
    let (key, entry) = match format {
        Format::JsonMcpServers => ("mcpServers", json_mcp_entry(state_file)),
        Format::JsonOpencode => ("mcp", opencode_entry(state_file)),
        _ => return Err("not a JSON config".into()),
    };
    let mut root: Value = match existing {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text)
            .map_err(|e| format!("invalid JSON config: {e}"))?,
        _ => json!({}),
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    if connect {
        let servers = obj
            .entry(key.to_string())
            .or_insert_with(|| json!({}));
        let smap = servers
            .as_object_mut()
            .ok_or_else(|| format!("`{key}` is not a JSON object"))?;
        if smap.get("forlite") == Some(&entry) && existing.map(|t| !t.trim().is_empty()).unwrap_or(false) {
            return Ok(None);
        }
        smap.insert("forlite".to_string(), entry);
    } else {
        let Some(servers) = obj.get_mut(key).and_then(Value::as_object_mut) else {
            return Ok(None);
        };
        if servers.remove("forlite").is_none() {
            return Ok(None);
        }
    }
    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())? + "\n";
    if existing.map(|t| t == out).unwrap_or(false) {
        return Ok(None);
    }
    Ok(Some(out))
}

// ---------------- TOML merge ----------------

fn toml_section_match(trimmed: &str) -> bool {
    trimmed == "[mcp_servers.forlite]"
        || trimmed == "[mcp_servers.\"forlite\"]"
        || trimmed.starts_with("[mcp_servers.forlite.")
        || trimmed.starts_with("[mcp_servers.\"forlite\".")
}

fn toml_remove(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let t = line.trim();
        if skipping {
            if t.starts_with('[') && !toml_section_match(t) {
                skipping = false;
            } else {
                continue;
            }
        }
        if toml_section_match(t) {
            skipping = true;
            continue;
        }
        out.push(line.to_string());
    }
    while out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    let mut s = out.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn toml_has_forlite(text: &str) -> bool {
    text.lines().any(|l| toml_section_match(l.trim()))
}

fn toml_merge(existing: Option<&str>, state_file: &str, connect: bool) -> Option<String> {
    let old = existing.unwrap_or("");
    let without = toml_remove(old);
    let out = if connect {
        let mut s = without;
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&codex_block(state_file));
        s
    } else {
        without
    };
    if existing.map(|t| t == out).unwrap_or(false) {
        return None;
    }
    if !connect && !toml_has_forlite(old) {
        return None;
    }
    Some(out)
}

// ---------------- YAML merge ----------------

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

fn is_content(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && !t.starts_with('#')
}

fn yaml_strip_forlite(block: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut skipping = false;
    for line in block {
        let ind = indent_of(line);
        let t = line.trim();
        if skipping {
            if is_content(line) && ind <= 2 {
                skipping = false;
            } else {
                continue;
            }
        }
        if is_content(line) && ind == 2 && (t == "forlite:" || t.starts_with("forlite:")) {
            skipping = true;
            continue;
        }
        out.push(line.clone());
    }
    out
}

fn yaml_has_forlite(text: &str) -> bool {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some(i) = lines.iter().position(|l| l.trim() == "mcp_servers:") else {
        return false;
    };
    let mut j = i + 1;
    while j < lines.len() {
        let l = &lines[j];
        if is_content(l) && indent_of(l) == 0 {
            break;
        }
        j += 1;
    }
    lines[i + 1..j]
        .iter()
        .any(|l| is_content(l) && indent_of(l) == 2 && l.trim().starts_with("forlite:"))
}

fn yaml_merge(existing: Option<&str>, state_file: &str, connect: bool) -> Option<String> {
    let old = existing.unwrap_or("");
    let mut lines: Vec<String> = old.lines().map(str::to_string).collect();
    let block = hermes_block(state_file);
    let header_idx = lines.iter().position(|l| l.trim() == "mcp_servers:");
    let out = if connect {
        if let Some(i) = header_idx {
            // Inline empty map: `mcp_servers: {}`.
            if lines[i].trim() == "mcp_servers: {}" {
                lines[i] = "mcp_servers:".to_string();
            }
            let mut j = i + 1;
            while j < lines.len() {
                if is_content(&lines[j]) && indent_of(&lines[j]) == 0 {
                    break;
                }
                j += 1;
            }
            let mut body = yaml_strip_forlite(&lines[i + 1..j]);
            while body.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
                body.pop();
            }
            let mut rebuilt = vec![lines[i].clone()];
            rebuilt.extend(body);
            for bl in block.lines() {
                rebuilt.push(bl.to_string());
            }
            let mut new_lines = lines[..i].to_vec();
            new_lines.extend(rebuilt);
            new_lines.extend(lines[j..].to_vec());
            new_lines.join("\n") + "\n"
        } else {
            let mut s = old.trim_end().to_string();
            if !s.is_empty() {
                s.push_str("\n\n");
            }
            s.push_str("mcp_servers:\n");
            s.push_str(&block);
            s
        }
    } else {
        let Some(i) = header_idx else {
            return None;
        };
        let mut j = i + 1;
        while j < lines.len() {
            if is_content(&lines[j]) && indent_of(&lines[j]) == 0 {
                break;
            }
            j += 1;
        }
        let body = yaml_strip_forlite(&lines[i + 1..j]);
        let only_header = body.iter().all(|l| l.trim().is_empty());
        let mut new_lines = lines[..i].to_vec();
        if only_header {
            // Remove the header we would otherwise leave empty.
            if new_lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
                new_lines.pop();
            }
        } else {
            new_lines.push(lines[i].clone());
            new_lines.extend(body);
        }
        new_lines.extend(lines[j..].to_vec());
        let mut s = new_lines.join("\n");
        while s.ends_with("\n\n") {
            s.pop();
        }
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s
    };
    if existing.map(|t| t.trim_end() == out.trim_end()).unwrap_or(out.trim().is_empty()) {
        return None;
    }
    Some(out)
}

// ---------------- atomic write + backup ----------------

fn atomic_write(path: &Path, content: &str, old: Option<&str>) -> Result<Option<PathBuf>, String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.tmp.{}.{}", std::process::id(), seq));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("cannot create temp file: {e}"))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("cannot write temp file: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("cannot sync temp file: {e}"))?;
    }
    let mut backup_path = None;
    if let Some(old_text) = old {
        let bak = parent.join(format!("{fname}.bak"));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&bak)
                .map_err(|e| format!("cannot create backup: {e}"))?;
            f.write_all(old_text.as_bytes())
                .map_err(|e| format!("cannot write backup: {e}"))?;
            f.sync_all()
                .map_err(|e| format!("cannot sync backup: {e}"))?;
        }
        backup_path = Some(bak);
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(backup_path)
}

fn apply(
    def: &HarnessDef,
    state_file: &str,
    connect: bool,
) -> Result<Option<PathBuf>, String> {
    let existing = if def.config_path.is_file() {
        Some(
            std::fs::read_to_string(&def.config_path)
                .map_err(|e| format!("cannot read {}: {e}", def.config_path.display()))?,
        )
    } else {
        None
    };
    let new_content: Option<String> = match def.format {
        Format::JsonMcpServers | Format::JsonOpencode => {
            json_merge(existing.as_deref(), def.format, state_file, connect)?
        }
        Format::TomlCodex => toml_merge(existing.as_deref(), state_file, connect),
        Format::YamlHermes => yaml_merge(existing.as_deref(), state_file, connect),
    };
    match new_content {
        Some(content) => atomic_write(&def.config_path, &content, existing.as_deref()),
        None => Ok(None),
    }
}

fn outcome(def: &HarnessDef, result: Result<Option<PathBuf>, String>, connect: bool) -> InstallOutcome {
    match result {
        Ok(Some(bak)) => InstallOutcome {
            harness: def.id.to_string(),
            name: def.name.to_string(),
            path: def.config_path.to_string_lossy().to_string(),
            changed: true,
            backup: Some(bak.to_string_lossy().to_string()),
            error: None,
        },
        Ok(None) => InstallOutcome {
            harness: def.id.to_string(),
            name: def.name.to_string(),
            path: def.config_path.to_string_lossy().to_string(),
            changed: false,
            backup: None,
            error: None,
        },
        Err(e) => {
            let _ = connect;
            InstallOutcome {
                harness: def.id.to_string(),
                name: def.name.to_string(),
                path: def.config_path.to_string_lossy().to_string(),
                changed: false,
                backup: None,
                error: Some(e),
            }
        }
    }
}

pub fn install_harness(home: &Path, id: &str, state_file: &str) -> InstallOutcome {
    let Some(def) = def_by_id(home, id) else {
        return InstallOutcome {
            harness: id.to_string(),
            name: id.to_string(),
            path: String::new(),
            changed: false,
            backup: None,
            error: Some(format!("unknown harness `{id}`")),
        };
    };
    let res = apply(&def, state_file, true);
    outcome(&def, res, true)
}

pub fn disconnect_harness(home: &Path, id: &str) -> InstallOutcome {
    let Some(def) = def_by_id(home, id) else {
        return InstallOutcome {
            harness: id.to_string(),
            name: id.to_string(),
            path: String::new(),
            changed: false,
            backup: None,
            error: Some(format!("unknown harness `{id}`")),
        };
    };
    let res = apply(&def, "", false);
    outcome(&def, res, false)
}

pub fn install_detected(home: &Path, state_file: &str) -> Vec<InstallOutcome> {
    defs(home)
        .into_iter()
        .filter(installed)
        .map(|d| {
            let res = apply(&d, state_file, true);
            outcome(&d, res, true)
        })
        .collect()
}

pub fn disconnect_detected(home: &Path) -> Vec<InstallOutcome> {
    defs(home)
        .into_iter()
        .filter(connected)
        .map(|d| {
            let res = apply(&d, "", false);
            outcome(&d, res, false)
        })
        .collect()
}

// ---------------- manual snippets ----------------

pub fn print_configs(state_file: &str) -> Vec<ConfigSnippet> {
    let json_generic = serde_json::to_string_pretty(&json!({
        "mcpServers": { "forlite": json_mcp_entry(state_file) }
    }))
    .unwrap_or_default();
    let json_opencode = serde_json::to_string_pretty(&json!({
        "mcp": { "forlite": opencode_entry(state_file) }
    }))
    .unwrap_or_default();
    vec![
        ConfigSnippet {
            label: "Generic JSON (Claude Code, Claude Desktop, Cursor, pi)".into(),
            language: "json".into(),
            content: json_generic,
        },
        ConfigSnippet {
            label: "OpenCode JSON".into(),
            language: "json".into(),
            content: json_opencode,
        },
        ConfigSnippet {
            label: "Codex config.toml".into(),
            language: "toml".into(),
            content: codex_block(state_file),
        },
        ConfigSnippet {
            label: "hermes-agent config.yaml".into(),
            language: "yaml".into(),
            content: format!("mcp_servers:\n{}", hermes_block(state_file)),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn mcp_bin_uses_exe_extension_on_windows() {
        let b = mcp_bin();
        assert!(b.to_ascii_lowercase().ends_with(".exe"), "unexpected mcp bin: {b}");
    }

    #[test]
    fn harness_configs_use_home() {
        let home = Path::new(r"C:\Users\analyst");
        let defs = defs(home);
        assert!(defs.iter().any(|d| d.id == "cursor" && d.config_path.ends_with("mcp.json")));
    }
}

pub fn print_config_text(state_file: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("Command: {}\n", mcp_bin()));
    out.push_str(&format!("Env: FORLITE_STATE_FILE={state_file}\n"));
    out.push_str(&format!("Args (optional): --state-file {state_file}\n"));
    for s in print_configs(state_file) {
        out.push_str(&format!("\n# {} ({})\n{}\n", s.label, s.language, s.content));
    }
    out
}
