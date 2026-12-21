//! Case registry (M5): one SQLite file per case inside a cases directory,
//! with title/created_at stored in `meta` (no evidence is touched).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseInfo {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub source_count: i64,
    #[serde(skip)]
    pub path: PathBuf,
}

pub fn default_cases_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("forlite").join("cases");
        }
    }
    if let Some(h) = std::env::var_os("HOME") {
        return PathBuf::from(h)
            .join(".local")
            .join("share")
            .join("forlite")
            .join("cases");
    }
    PathBuf::from("cases")
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn case_path(dir: &Path, id: &str) -> Result<PathBuf> {
    if !valid_id(id) {
        bail!("invalid case id");
    }
    Ok(dir.join(format!("{id}.db")))
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("case-{}-{:x}", now_secs(), nanos)
}

/// Create a new case database and return its metadata.
pub fn create_case(dir: &Path, title: &str) -> Result<CaseInfo> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let title = title.trim();
    let title = if title.is_empty() { "Untitled case" } else { title };
    let mut id = new_id();
    let mut path = case_path(dir, &id)?;
    let mut tries = 0;
    while path.exists() {
        tries += 1;
        if tries > 20 {
            bail!("cannot allocate a unique case id");
        }
        id = format!("{id}-{tries}");
        path = case_path(dir, &id)?;
    }
    let now = now_secs();
    let db = Db::open(&path)?;
    db.set_meta("title", title)?;
    db.set_meta("created_at", &now.to_string())?;
    drop(db);
    read_case_info(dir, &id)?.context("new case disappeared")
}

fn file_mtime(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_case_info(dir: &Path, id: &str) -> Result<Option<CaseInfo>> {
    let path = case_path(dir, id)?;
    if !path.is_file() {
        return Ok(None);
    }
    let conn = match Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(_) => return Ok(None),
    };
    let meta = |k: &str| -> Option<String> {
        conn.query_row("SELECT v FROM meta WHERE k=?1", params![k], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    };
    let title = meta("title").unwrap_or_else(|| id.to_string());
    let created_at = meta("created_at")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let source_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM source", [], |r| r.get(0))
        .unwrap_or(0);
    let mut updated_at = file_mtime(&path);
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{}", path.display(), suffix));
        if side.exists() {
            updated_at = updated_at.max(file_mtime(&side));
        }
    }
    Ok(Some(CaseInfo {
        id: id.to_string(),
        title,
        created_at,
        updated_at,
        source_count,
        path,
    }))
}

/// List saved cases, most recently modified first.
pub fn list_cases(dir: &Path) -> Result<Vec<CaseInfo>> {
    let _ = std::fs::create_dir_all(dir);
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("db") {
            continue;
        }
        let Some(id) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !valid_id(id) {
            continue;
        }
        if let Ok(Some(info)) = read_case_info(dir, id) {
            out.push(info);
        }
    }
    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    Ok(out)
}

/// Remove a case database (and its WAL/SHM sidecars). Evidence is untouched.
pub fn delete_case(dir: &Path, id: &str) -> Result<()> {
    let path = case_path(dir, id)?;
    if !path.exists() {
        bail!("case not found");
    }
    for p in [
        path.clone(),
        PathBuf::from(format!("{}-wal", path.display())),
        PathBuf::from(format!("{}-shm", path.display())),
    ] {
        match std::fs::remove_file(&p) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("cannot remove {}", p.display())),
        }
    }
    Ok(())
}

/// Title for an existing case file (used when `--case PATH` is passed directly).
pub fn title_for_path(path: &Path) -> String {
    if let Ok(conn) = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        if let Ok(Some(t)) = conn
            .query_row("SELECT v FROM meta WHERE k='title'", [], |r| r.get::<_, String>(0))
            .optional()
        {
            return t;
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "case".into())
}
