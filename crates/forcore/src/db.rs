//! Skema dan akses SQLite. Satu case = satu file .db.
//!
//! Model: source (evidence) -> volume (partisi/filesystem) -> node (entry).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

pub const SCHEMA_VERSION: i64 = 2;

pub const KIND_FILE: u8 = 1;
pub const KIND_DIR: u8 = 2;
pub const KIND_LINK: u8 = 3;
pub const KIND_OTHER: u8 = 4;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS source (
  id        INTEGER PRIMARY KEY,
  path      TEXT    NOT NULL,
  format    TEXT    NOT NULL,
  size      INTEGER NOT NULL,
  added_at  INTEGER NOT NULL,
  state     TEXT    NOT NULL DEFAULT 'queued',
  error     TEXT,
  work_path TEXT
);

CREATE TABLE IF NOT EXISTS volume (
  id        INTEGER PRIMARY KEY,
  source_id INTEGER NOT NULL REFERENCES source(id) ON DELETE CASCADE,
  idx       INTEGER NOT NULL,
  offset    INTEGER NOT NULL,
  length    INTEGER NOT NULL,
  fs_type   TEXT    NOT NULL,
  label     TEXT,
  uuid      TEXT
);
CREATE INDEX IF NOT EXISTS volume_source ON volume(source_id);

CREATE TABLE IF NOT EXISTS node (
  id          INTEGER PRIMARY KEY,
  volume_id   INTEGER NOT NULL REFERENCES volume(id) ON DELETE CASCADE,
  inode       INTEGER NOT NULL,
  parent_path TEXT    NOT NULL,
  path        TEXT    NOT NULL,
  name        TEXT    NOT NULL,
  kind        INTEGER NOT NULL,
  size        INTEGER NOT NULL,
  mode        INTEGER NOT NULL,
  uid         INTEGER NOT NULL,
  gid         INTEGER NOT NULL,
  atime       INTEGER NOT NULL DEFAULT 0,
  mtime       INTEGER NOT NULL DEFAULT 0,
  ctime       INTEGER NOT NULL DEFAULT 0,
  crtime      INTEGER NOT NULL DEFAULT 0,
  deleted     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS node_dir   ON node(volume_id, parent_path, name);
CREATE INDEX IF NOT EXISTS node_path  ON node(volume_id, path);
CREATE INDEX IF NOT EXISTS node_inode ON node(volume_id, inode);
CREATE INDEX IF NOT EXISTS node_mtime ON node(volume_id, mtime);

CREATE VIRTUAL TABLE IF NOT EXISTS node_fts USING fts5(path, content, tokenize='unicode61');
"#;

#[derive(Debug, Clone)]
pub struct SourceRec {
    pub id: i64,
    pub path: String,
    pub format: String,
    pub size: i64,
    pub state: String,
    pub error: Option<String>,
    /// Path yang dipakai tool eksternal (fls/icat/scan): file asli untuk raw,
    /// atau raw sparse cache untuk VDI/VMDK.
    pub work_path: Option<String>,
}

impl SourceRec {
    pub fn work(&self) -> &str {
        self.work_path.as_deref().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone)]
pub struct VolumeRec {
    pub id: i64,
    pub source_id: i64,
    pub idx: i64,
    pub offset: i64,
    pub length: i64,
    pub fs_type: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NodeRec {
    pub id: i64,
    pub inode: i64,
    pub name: String,
    pub path: String,
    pub kind: u8,
    pub size: i64,
    pub mode: u32,
    pub uid: i64,
    pub gid: i64,
    pub mtime: i64,
    pub deleted: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub total: i64,
    pub dirs: i64,
    pub files: i64,
    pub deleted: i64,
    pub bytes: i64,
}

pub struct Db {
    pub conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("tidak bisa membuat direktori {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("tidak bisa membuka case {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -131072_i64)?; // 128 MiB
        conn.execute_batch(SCHEMA)?;
        let db = Self { conn };
        db.conn
            .execute("INSERT OR REPLACE INTO meta(k,v) VALUES('schema_version', ?1)", params![SCHEMA_VERSION.to_string()])?;
        Ok(db)
    }

    pub fn add_source(&self, path: &str, format: &str, size: i64) -> Result<i64> {
        let now = now_secs();
        self.conn.execute(
            "INSERT INTO source(path, format, size, added_at, state) VALUES(?1,?2,?3,?4,'queued')",
            params![path, format, size, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_source_work_path(&self, id: i64, work_path: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE source SET work_path=?2 WHERE id=?1",
            params![id, work_path],
        )?;
        Ok(())
    }

    pub fn set_source_state(&self, id: i64, state: &str, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE source SET state=?2, error=?3 WHERE id=?1",
            params![id, state, error],
        )?;
        Ok(())
    }

    pub fn add_volume(
        &self,
        source_id: i64,
        idx: i64,
        offset: i64,
        length: i64,
        fs_type: &str,
        label: Option<&str>,
        uuid: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO volume(source_id, idx, offset, length, fs_type, label, uuid)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![source_id, idx, offset, length, fs_type, label, uuid],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn sources(&self) -> Result<Vec<SourceRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, format, size, state, error, work_path FROM source ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SourceRec {
                id: r.get(0)?,
                path: r.get(1)?,
                format: r.get(2)?,
                size: r.get(3)?,
                state: r.get(4)?,
                error: r.get(5)?,
                work_path: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn volumes(&self, source_id: i64) -> Result<Vec<VolumeRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, source_id, idx, offset, length, fs_type, label
             FROM volume WHERE source_id=?1 ORDER BY idx",
        )?;
        let rows = stmt.query_map(params![source_id], |r| {
            Ok(VolumeRec {
                id: r.get(0)?,
                source_id: r.get(1)?,
                idx: r.get(2)?,
                offset: r.get(3)?,
                length: r.get(4)?,
                fs_type: r.get(5)?,
                label: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Lazy directory listing: hanya anak langsung dari satu direktori.
    pub fn list_dir(
        &self,
        volume_id: i64,
        parent_path: &str,
        limit: usize,
        deleted: Option<bool>,
    ) -> Result<Vec<NodeRec>> {
        let mut sql = String::from(
            "SELECT id, inode, name, path, kind, size, mode, uid, gid, mtime, deleted
             FROM node WHERE volume_id=?1 AND parent_path=?2",
        );
        if let Some(d) = deleted {
            sql.push_str(if d { " AND deleted=1" } else { " AND deleted=0" });
        }
        sql.push_str(" ORDER BY kind DESC, name COLLATE NOCASE LIMIT ?3");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![volume_id, parent_path, limit as i64], |r| {
            Ok(NodeRec {
                id: r.get(0)?,
                inode: r.get(1)?,
                name: r.get(2)?,
                path: r.get(3)?,
                kind: r.get(4)?,
                size: r.get(5)?,
                mode: r.get(6)?,
                uid: r.get(7)?,
                gid: r.get(8)?,
                mtime: r.get(9)?,
                deleted: r.get::<_, i64>(10)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn find_path(&self, volume_id: i64, path: &str) -> Result<Option<NodeRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, inode, name, path, kind, size, mode, uid, gid, mtime, deleted
             FROM node WHERE volume_id=?1 AND path=?2 LIMIT 1",
        )?;
        let row = stmt
            .query_row(params![volume_id, path], |r| {
                Ok(NodeRec {
                    id: r.get(0)?,
                    inode: r.get(1)?,
                    name: r.get(2)?,
                    path: r.get(3)?,
                    kind: r.get(4)?,
                    size: r.get(5)?,
                    mode: r.get(6)?,
                    uid: r.get(7)?,
                    gid: r.get(8)?,
                    mtime: r.get(9)?,
                    deleted: r.get::<_, i64>(10)? != 0,
                })
            })
            .optional()?;
        Ok(row)
    }

    /// Pencarian nama/path (M0: substring; M2 pindah ke FTS5).
    pub fn search_paths(&self, volume_id: i64, needle: &str, limit: usize) -> Result<Vec<NodeRec>> {
        let pat = format!("%{}%", needle);
        let mut stmt = self.conn.prepare(
            "SELECT id, inode, name, path, kind, size, mode, uid, gid, mtime, deleted
             FROM node WHERE volume_id=?1 AND path LIKE ?2 ESCAPE '\\'
             ORDER BY size DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![volume_id, pat, limit as i64], |r| {
            Ok(NodeRec {
                id: r.get(0)?,
                inode: r.get(1)?,
                name: r.get(2)?,
                path: r.get(3)?,
                kind: r.get(4)?,
                size: r.get(5)?,
                mode: r.get(6)?,
                uid: r.get(7)?,
                gid: r.get(8)?,
                mtime: r.get(9)?,
                deleted: r.get::<_, i64>(10)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn stats(&self, volume_id: i64) -> Result<Stats> {
        let mut stmt = self.conn.prepare(
            "SELECT COUNT(*),
                    SUM(CASE WHEN kind=2 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN kind=1 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN deleted=1 THEN 1 ELSE 0 END),
                    SUM(size)
             FROM node WHERE volume_id=?1",
        )?;
        let s = stmt.query_row(params![volume_id], |r| {
            Ok(Stats {
                total: r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                dirs: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                files: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                deleted: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                bytes: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
            })
        })?;
        Ok(s)
    }
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
