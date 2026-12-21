//! Web artifacts (M9): parser khusus History/Downloads/Bookmarks JSON/SQLite
//! untuk Chrome/Chromium dan Firefox. Bukan SQLite viewer generik; DB browser
//! dibaca lewat salinan temp read-only.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::db::{Db, KIND_FILE};
use crate::image::Image;
use crate::luks::CryptCtx;
use crate::ops;

pub const MAX_WEB_ROWS: usize = 2000;
pub const MAX_WEB_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const CHROME_EPOCH_OFFSET: i64 = 11_644_473_600;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebHistory {
    pub time: i64,
    pub url: String,
    pub title: String,
    pub host: String,
    pub ip_literal: bool,
    pub visit_count: i64,
    pub source_id: i64,
    pub volume_id: i64,
    pub node_id: i64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebDownload {
    pub time: i64,
    pub url: String,
    pub host: String,
    pub ip_literal: bool,
    pub target_path: String,
    pub total_bytes: i64,
    pub received_bytes: i64,
    pub state: String,
    pub source_id: i64,
    pub volume_id: i64,
    pub node_id: i64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebBookmark {
    pub title: String,
    pub url: String,
    pub host: String,
    pub ip_literal: bool,
    pub folder: String,
    pub source_id: i64,
    pub volume_id: i64,
    pub node_id: i64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebSearch {
    pub time: i64,
    pub engine: String,
    pub query: String,
    pub url: String,
    pub source_id: i64,
    pub volume_id: i64,
    pub node_id: i64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebScan {
    pub history: Vec<WebHistory>,
    pub downloads: Vec<WebDownload>,
    pub bookmarks: Vec<WebBookmark>,
    pub search: Vec<WebSearch>,
    pub files_scanned: usize,
    pub notes: Vec<String>,
    pub truncated: bool,
}

/// Ekstrak host dari URL (tanpa crate eksternal).
pub fn host_of(url: &str) -> String {
    let rest = match url.find("://") {
        Some(i) => &url[i + 3..],
        None => url,
    };
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.starts_with('[') {
        // IPv6 literal [::1]:8080
        if let Some(close) = host.find(']') {
            return host[..=close].to_string();
        }
    }
    host.split(':').next().unwrap_or(host).to_ascii_lowercase()
}

/// Apakah host berupa alamat IP literal?
pub fn is_ip_literal(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    if h.contains(':') {
        // Very light IPv6 check: hex digits and colons only.
        return !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
    }
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts
        .iter()
        .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u16>().map(|v| v <= 255).unwrap_or(false))
}

pub fn is_web_candidate(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(
        l.as_str(),
        "history" | "places.sqlite" | "bookmarks" | "history.db"
    )
}

/// SQLite WAL/SHM sidecar files that belong to a browser history database.
fn is_web_sidecar(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(
        l.as_str(),
        "history-wal"
            | "history-shm"
            | "history.db-wal"
            | "history.db-shm"
            | "places.sqlite-wal"
            | "places.sqlite-shm"
    )
}

fn chrome_ts(t: i64) -> i64 {
    if t <= 0 {
        0
    } else {
        t / 1_000_000 - CHROME_EPOCH_OFFSET
    }
}

fn firefox_ts(t: i64) -> i64 {
    if t <= 0 {
        0
    } else {
        t / 1_000_000
    }
}

/// Safe temporary copy of a browser SQLite DB (plus optional WAL/SHM
/// sidecars). The evidence itself is never opened directly and never written.
struct TempDb {
    dir: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl TempDb {
    fn new(data: &[u8], wal: Option<&[u8]>, shm: Option<&[u8]>) -> Option<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "forlite_web_{}_{}_{}.d",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("db.sqlite");
        if std::fs::write(&path, data).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
        if let Some(w) = wal {
            let _ = std::fs::write(dir.join("db.sqlite-wal"), w);
        }
        if let Some(s) = shm {
            let _ = std::fs::write(dir.join("db.sqlite-shm"), s);
        }
        Some(Self { dir, path })
    }
    fn open(&self) -> Result<Connection> {
        // Read-write on the throwaway copy so SQLite can recover the WAL;
        // the original evidence bytes are never touched.
        Ok(Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?)
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

fn has_col(conn: &Connection, table: &str, col: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return false;
    };
    for n in rows.flatten() {
        if n == col {
            return true;
        }
    }
    false
}

fn parse_chrome_sqlite(
    bytes: &[u8],
    wal: Option<&[u8]>,
    shm: Option<&[u8]>,
    out: &mut WebScan,
    meta: (&i64, &i64, &i64, &str),
) -> Result<()> {
    let (source_id, volume_id, node_id, path) = (*meta.0, *meta.1, *meta.2, meta.3);
    let Some(tmp) = TempDb::new(bytes, wal, shm) else {
        out.notes.push("cannot create temporary browser DB copy".into());
        return Ok(());
    };
    let conn = tmp.open()?;

    if table_exists(&conn, "urls") {
        if table_exists(&conn, "visits") {
            let sql = "SELECT u.url, COALESCE(u.title,''), v.visit_time, COALESCE(u.visit_count,0)
                       FROM visits v JOIN urls u ON u.id = v.url
                       ORDER BY v.visit_time DESC LIMIT ?1";
            if let Ok(mut stmt) = conn.prepare(sql) {
                if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        let host = host_of(&row.0);
                        out.history.push(WebHistory {
                            time: chrome_ts(row.2),
                            url: row.0,
                            title: row.1,
                            ip_literal: is_ip_literal(&host),
                            host,
                            visit_count: row.3,
                            source_id,
                            volume_id,
                            node_id,
                            path: path.to_string(),
                        });
                    }
                }
            }
        } else {
            let sql = "SELECT url, COALESCE(title,''), last_visit_time, COALESCE(visit_count,0)
                       FROM urls ORDER BY last_visit_time DESC LIMIT ?1";
            if let Ok(mut stmt) = conn.prepare(sql) {
                if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        let host = host_of(&row.0);
                        out.history.push(WebHistory {
                            time: chrome_ts(row.2),
                            url: row.0,
                            title: row.1,
                            ip_literal: is_ip_literal(&host),
                            host,
                            visit_count: row.3,
                            source_id,
                            volume_id,
                            node_id,
                            path: path.to_string(),
                        });
                    }
                }
            }
        }
    }

    if table_exists(&conn, "downloads") {
        let url_expr = if table_exists(&conn, "downloads_url_chains") {
            "COALESCE((SELECT c.url FROM downloads_url_chains c WHERE c.id = d.id ORDER BY c.chain_index LIMIT 1), '')"
        } else {
            "''"
        };
        let target_col = if has_col(&conn, "downloads", "target_path") {
            "target_path"
        } else {
            "''"
        };
        let sql = format!(
            "SELECT {url_expr}, COALESCE({target_col},''), COALESCE(d.total_bytes,0),
                    COALESCE(d.received_bytes,0), COALESCE(d.state,0), COALESCE(d.start_time,0)
             FROM downloads d ORDER BY d.start_time DESC LIMIT {}",
            MAX_WEB_ROWS
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            }) {
                for row in rows.flatten() {
                    let host = host_of(&row.0);
                    let ip_literal = is_ip_literal(&host);
                    let state = match row.4 {
                        0 => "in progress",
                        1 => "complete",
                        2 => "cancelled",
                        3 => "interrupted",
                        _ => "unknown",
                    };
                    out.downloads.push(WebDownload {
                        time: chrome_ts(row.5),
                        url: row.0,
                        host,
                        ip_literal,
                        target_path: row.1,
                        total_bytes: row.2,
                        received_bytes: row.3,
                        state: state.to_string(),
                        source_id,
                        volume_id,
                        node_id,
                        path: path.to_string(),
                    });
                }
            }
        }
    }

    if table_exists(&conn, "keyword_search_terms") {
        let sql = "SELECT COALESCE(k.short_name,''), t.term, COALESCE(u.url,''), COALESCE(u.last_visit_time,0)
                   FROM keyword_search_terms t
                   LEFT JOIN urls u ON u.id = t.url_id
                   LEFT JOIN keywords k ON k.id = t.keyword_id
                   ORDER BY u.last_visit_time DESC LIMIT ?1";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            }) {
                for row in rows.flatten() {
                    out.search.push(WebSearch {
                        time: chrome_ts(row.3),
                        engine: row.0,
                        query: row.1,
                        url: row.2,
                        source_id,
                        volume_id,
                        node_id,
                        path: path.to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn parse_firefox_sqlite(
    bytes: &[u8],
    wal: Option<&[u8]>,
    shm: Option<&[u8]>,
    out: &mut WebScan,
    meta: (&i64, &i64, &i64, &str),
) -> Result<()> {
    let (source_id, volume_id, node_id, path) = (*meta.0, *meta.1, *meta.2, meta.3);
    let Some(tmp) = TempDb::new(bytes, wal, shm) else {
        out.notes.push("cannot create temporary browser DB copy".into());
        return Ok(());
    };
    let conn = tmp.open()?;
    if table_exists(&conn, "moz_places") {
        if table_exists(&conn, "moz_historyvisits") {
            let sql = "SELECT p.url, COALESCE(p.title,''), h.visit_date, COALESCE(p.visit_count,0)
                       FROM moz_historyvisits h JOIN moz_places p ON p.id = h.place_id
                       ORDER BY h.visit_date DESC LIMIT ?1";
            if let Ok(mut stmt) = conn.prepare(sql) {
                if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        let host = host_of(&row.0);
                        out.history.push(WebHistory {
                            time: firefox_ts(row.2),
                            url: row.0,
                            title: row.1,
                            ip_literal: is_ip_literal(&host),
                            host,
                            visit_count: row.3,
                            source_id,
                            volume_id,
                            node_id,
                            path: path.to_string(),
                        });
                    }
                }
            }
        }
    }
    if table_exists(&conn, "moz_annos") && table_exists(&conn, "moz_anno_attributes") {
        let sql = "SELECT COALESCE(p.url,''), a.content, COALESCE(p.title,'')
                   FROM moz_annos a
                   JOIN moz_anno_attributes n ON n.id = a.anno_attribute_id
                   LEFT JOIN moz_places p ON p.id = a.place_id
                   WHERE n.name = 'downloads/destinationFileURI' LIMIT ?1";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let target = row.1.strip_prefix("file://").unwrap_or(&row.1).to_string();
                    let host = host_of(&row.0);
                    out.downloads.push(WebDownload {
                        time: 0,
                        url: row.0,
                        host,
                        ip_literal: false,
                        target_path: target,
                        total_bytes: 0,
                        received_bytes: 0,
                        state: "complete".into(),
                        source_id,
                        volume_id,
                        node_id,
                        path: path.to_string(),
                    });
                }
            }
        }
    }
    if table_exists(&conn, "moz_bookmarks") {
        // Map folder id -> title untuk resolusi folder.
        let mut folders: HashMap<i64, String> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, COALESCE(title,'') FROM moz_bookmarks") {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                for (id, title) in rows.flatten() {
                    folders.insert(id, title);
                }
            }
        }
        let sql = "SELECT COALESCE(b.title,''), p.url, COALESCE(b.parent,0)
                   FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk
                   WHERE b.type = 1 AND p.url IS NOT NULL
                   ORDER BY b.id LIMIT ?1";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let host = host_of(&row.1);
                    let ip_literal = is_ip_literal(&host);
                    let folder = folders.get(&row.2).cloned().unwrap_or_default();
                    out.bookmarks.push(WebBookmark {
                        title: row.0,
                        url: row.1,
                        host,
                        ip_literal,
                        folder,
                        source_id,
                        volume_id,
                        node_id,
                        path: path.to_string(),
                    });
                }
            }
        }
    }
    // Search queries diambil dari URL mesin pencari di history (bila ada).
    if table_exists(&conn, "moz_places") {
        let sql = "SELECT url, COALESCE(title,''), COALESCE(last_visit_date,0) FROM moz_places
                   WHERE url LIKE '%google.%/search%' OR url LIKE '%bing.com/search%'
                      OR url LIKE '%duckduckgo.com%' OR url LIKE '%search.yahoo.%'
                   ORDER BY last_visit_date DESC LIMIT ?1";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map([MAX_WEB_ROWS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    if let Some(q) = url_query_param(&row.0, "q") {
                        let host = host_of(&row.0);
                        out.search.push(WebSearch {
                            time: firefox_ts(row.2),
                            engine: host,
                            query: q,
                            url: row.0,
                            source_id,
                            volume_id,
                            node_id,
                            path: path.to_string(),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn url_query_param(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    let q = q.split('#').next().unwrap_or(q);
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k.eq_ignore_ascii_case(key) {
                let decoded = v
                    .replace('+', " ")
                    .replace("%20", " ")
                    .replace("%3A", ":")
                    .replace("%2F", "/");
                if !decoded.trim().is_empty() {
                    return Some(decoded);
                }
            }
        }
    }
    None
}

fn parse_chrome_bookmarks_json(
    bytes: &[u8],
    out: &mut WebScan,
    meta: (&i64, &i64, &i64, &str),
) {
    let (source_id, volume_id, node_id, path) = (*meta.0, *meta.1, *meta.2, meta.3);
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        out.notes.push(format!("{path}: invalid bookmarks JSON"));
        return;
    };
    let mut stack: Vec<(String, serde_json::Value)> = Vec::new();
    if let Some(roots) = v.get("roots").and_then(|r| r.as_object()) {
        for (name, node) in roots {
            stack.push((name.clone(), node.clone()));
        }
    } else {
        stack.push((String::new(), v));
    }
    while let Some((folder, node)) = stack.pop() {
        if out.bookmarks.len() >= MAX_WEB_ROWS {
            out.truncated = true;
            break;
        }
        if node.get("type").and_then(|t| t.as_str()) == Some("url") {
            let url = node.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
            let title = node.get("name").and_then(|u| u.as_str()).unwrap_or("").to_string();
            let host = host_of(&url);
            out.bookmarks.push(WebBookmark {
                title,
                url,
                host: host.clone(),
                ip_literal: is_ip_literal(&host),
                folder: folder.clone(),
                source_id,
                volume_id,
                node_id,
                path: path.to_string(),
            });
        } else if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
            let name = node.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let next_folder = if name.is_empty() { folder } else { name };
            for c in children.iter().rev() {
                stack.push((next_folder.clone(), c.clone()));
            }
        }
    }
}

fn parse_one_file(
    name: &str,
    data: &[u8],
    wal: Option<&[u8]>,
    shm: Option<&[u8]>,
    out: &mut WebScan,
    meta: (&i64, &i64, &i64, &str),
) {
    let l = name.to_ascii_lowercase();
    if l == "bookmarks" || l.ends_with(".json") {
        let trimmed = data.iter().position(|b| !b.is_ascii_whitespace()).map(|i| &data[i..]).unwrap_or(data);
        if trimmed.starts_with(b"{") {
            parse_chrome_bookmarks_json(trimmed, out, meta);
        }
        return;
    }
    if !(l == "history" || l == "history.db" || l == "places.sqlite") {
        return;
    }
    let Some(tmp) = TempDb::new(data, wal, shm) else {
        out.notes.push("cannot create temporary browser DB copy".into());
        return;
    };
    let is_sqlite = tmp
        .open()
        .ok()
        .and_then(|c| {
            c.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
                .ok()
        })
        .is_some();
    if !is_sqlite {
        out.notes.push(format!("{}: not a readable SQLite database", meta.3));
        return;
    }
    let conn = tmp.open().ok();
    let foo = conn.as_ref().map(|c| table_exists(c, "moz_places")).unwrap_or(false);
    let chrome = conn.as_ref().map(|c| table_exists(c, "urls")).unwrap_or(false);
    drop(conn);
    drop(tmp);
    if foo {
        if let Err(e) = parse_firefox_sqlite(data, wal, shm, out, meta) {
            out.notes.push(format!("{}: firefox parse failed: {e:#}", meta.3));
        }
    } else if chrome {
        if let Err(e) = parse_chrome_sqlite(data, wal, shm, out, meta) {
            out.notes.push(format!("{}: chrome parse failed: {e:#}", meta.3));
        }
    } else {
        out.notes.push(format!(
            "{}: unknown browser database schema (skipped)",
            meta.3
        ));
    }
}

/// Scan semua file browser artifacts di case.
pub fn scan_case(db: &Db, keys: &HashMap<i64, Arc<CryptCtx>>) -> Result<WebScan> {
    let mut out = WebScan::default();
    'outer: for src in db.sources()? {
        let img = match Image::open(&src.path) {
            Ok(i) => i,
            Err(e) => {
                out.notes.push(format!("source #{}: cannot open: {e:#}", src.id));
                continue;
            }
        };
        for vol in db.volumes(src.id)? {
            if vol.fs_type == "luks" {
                continue;
            }
            let key = keys.get(&vol.id).cloned();
            if vol.luks_meta().is_some() && key.is_none() {
                continue;
            }
            let view = match ops::open_view_with_key(&img, &vol, key.as_ref()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let nodes = db.nodes_for_volume(vol.id)?;
            let mut by_path: HashMap<String, usize> = HashMap::new();
            for (i, n) in nodes.iter().enumerate() {
                if n.kind == KIND_FILE || is_web_sidecar(&n.name) {
                    by_path.insert(n.path.to_ascii_lowercase(), i);
                }
            }
            let read_sidecar = |side_path: &str| -> Option<Vec<u8>> {
                let idx = *by_path.get(side_path)?;
                let sc = nodes.get(idx)?;
                if sc.size > MAX_WEB_FILE_BYTES as i64 {
                    return None;
                }
                let want = (sc.size.max(0) as usize).min(MAX_WEB_FILE_BYTES).max(1);
                ops::read_node_with_view(&view, &src, &vol, sc, want).ok()
            };
            for n in nodes.iter() {
                if n.kind != KIND_FILE || !is_web_candidate(&n.name) {
                    continue;
                }
                if out.files_scanned >= 100 {
                    out.truncated = true;
                    break 'outer;
                }
                if n.size > MAX_WEB_FILE_BYTES as i64 {
                    out.notes.push(format!("{}: file too large ({} bytes), skipped", n.path, n.size));
                    continue;
                }
                let want = (n.size.max(0) as usize).min(MAX_WEB_FILE_BYTES).max(1);
                let data = match ops::read_node_with_view(&view, &src, &vol, n, want) {
                    Ok(d) => d,
                    Err(e) => {
                        out.notes.push(format!("{}: read failed: {e:#}", n.path));
                        continue;
                    }
                };
                let wal = read_sidecar(&format!("{}-wal", n.path.to_ascii_lowercase()));
                let shm = read_sidecar(&format!("{}-shm", n.path.to_ascii_lowercase()));
                out.files_scanned += 1;
                parse_one_file(
                    &n.name,
                    &data,
                    wal.as_deref(),
                    shm.as_deref(),
                    &mut out,
                    (&src.id, &vol.id, &n.id, &n.path),
                );
            }
        }
    }
    out.history.sort_by(|a, b| b.time.cmp(&a.time));
    out.downloads.sort_by(|a, b| b.time.cmp(&a.time));
    out.search.sort_by(|a, b| b.time.cmp(&a.time));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_ip() {
        assert_eq!(host_of("https://Example.COM:8443/a?b=1"), "example.com");
        assert_eq!(host_of("http://192.168.1.5/x"), "192.168.1.5");
        assert!(is_ip_literal("10.0.0.1"));
        assert!(is_ip_literal("[::1]"));
        assert!(!is_ip_literal("example.com"));
        assert_eq!(url_query_param("https://x/search?q=hello+world&x=1", "q").as_deref(), Some("hello world"));
    }
}
