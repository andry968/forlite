//! Skema dan akses SQLite. Satu case = satu file .db.
//!
//! Model: source (evidence) -> volume (partisi/filesystem) -> node (entry).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

pub const SCHEMA_VERSION: i64 = 7;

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
  uuid      TEXT,
  name      TEXT,
  map_json  TEXT,
  luks_json TEXT
);
CREATE INDEX IF NOT EXISTS volume_source ON volume(source_id);

CREATE TABLE IF NOT EXISTS tag (
  id         INTEGER PRIMARY KEY,
  node_id    INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
  label      TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  UNIQUE(node_id, label)
);
CREATE INDEX IF NOT EXISTS tag_node  ON tag(node_id);
CREATE INDEX IF NOT EXISTS tag_label ON tag(label);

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

CREATE TABLE IF NOT EXISTS hash_cache (
  node_id     INTEGER PRIMARY KEY REFERENCES node(id) ON DELETE CASCADE,
  size        INTEGER NOT NULL,
  sha256      TEXT    NOT NULL,
  sha1        TEXT    NOT NULL DEFAULT '',
  md5         TEXT    NOT NULL,
  computed_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS note (
  id         INTEGER PRIMARY KEY,
  node_id    INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS note_node ON note(node_id);

CREATE TABLE IF NOT EXISTS artifact_cache (
  kind       TEXT PRIMARY KEY,
  sig        TEXT NOT NULL,
  data       TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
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
    pub uuid: Option<String>,
    /// Nama logical volume (LVM) atau nama partisi, kalau ada.
    pub name: Option<String>,
    /// JSON `Vec<Segment>` untuk volume yang tidak linear (LVM).
    pub map_json: Option<String>,
    /// JSON `LuksMeta` (metadata header LUKS non-rahasia) kalau volume ini
    /// adalah container LUKS, baik masih terkunci maupun sudah di-unlock.
    pub luks_json: Option<String>,
}

impl VolumeRec {
    pub fn segments(&self) -> Option<Vec<crate::view::Segment>> {
        let j = self.map_json.as_deref()?;
        serde_json::from_str(j).ok()
    }

    pub fn luks_meta(&self) -> Option<crate::luks::LuksMeta> {
        let j = self.luks_json.as_deref()?;
        serde_json::from_str(j).ok()
    }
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
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub crtime: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct HashCacheRec {
    pub node_id: i64,
    pub size: i64,
    pub sha256: String,
    pub sha1: String,
    pub md5: String,
    pub computed_at: i64,
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub total: i64,
    pub dirs: i64,
    pub files: i64,
    pub deleted: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone)]
pub struct ContentHit {
    pub node: NodeRec,
    pub volume_id: i64,
    pub source_id: i64,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct TimelineRow {
    pub id: i64,
    pub volume_id: i64,
    pub source_id: i64,
    pub vol_idx: i64,
    pub vol_name: Option<String>,
    pub inode: i64,
    pub name: String,
    pub path: String,
    pub kind: u8,
    pub size: i64,
    pub mode: u32,
    pub uid: i64,
    pub gid: i64,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub crtime: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct DeletedRow {
    pub node: NodeRec,
    pub volume_id: i64,
    pub source_id: i64,
    pub fs_type: String,
    pub volume_label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NoteRec {
    pub id: i64,
    pub node_id: i64,
    pub body: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NoteView {
    pub id: i64,
    pub node_id: i64,
    pub body: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub path: String,
    pub name: String,
    pub volume_id: i64,
    pub source_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct TagView {
    pub id: i64,
    pub node_id: i64,
    pub label: String,
    pub created_at: i64,
    pub path: String,
    pub name: String,
    pub volume_id: i64,
    pub source_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct RemoveSourceInfo {
    pub source_id: i64,
    pub volumes: Vec<i64>,
    pub entries: i64,
}

pub struct Db {
    pub conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create directory {}", dir.display()))?;
        }
        let conn = Connection::open(path)
                            .with_context(|| format!("cannot open case {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -131072_i64)?; // 128 MiB
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        // Migrasi ringan dari case M0/M1: tambah kolom yang belum ada.
        ensure_column(&conn, "volume", "name", "TEXT")?;
        ensure_column(&conn, "volume", "map_json", "TEXT")?;
        ensure_column(&conn, "volume", "luks_json", "TEXT")?;
        ensure_column(&conn, "hash_cache", "sha1", "TEXT NOT NULL DEFAULT ''")?;
        let db = Self { conn };
        db.conn.execute(
            "INSERT OR REPLACE INTO meta(k,v) VALUES('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
        Ok(db)
    }

    pub fn get_meta(&self, k: &str) -> Result<Option<String>> {
        let v = self
            .conn
            .query_row("SELECT v FROM meta WHERE k=?1", params![k], |r| r.get(0))
            .optional()?;
        Ok(v)
    }

    pub fn set_meta(&self, k: &str, v: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta(k, v) VALUES(?1, ?2)",
            params![k, v],
        )?;
        Ok(())
    }

    pub fn get_hash_cache(&self, node_id: i64) -> Result<Option<HashCacheRec>> {
        let row = self
            .conn
            .query_row(
                "SELECT node_id, size, sha256, sha1, md5, computed_at FROM hash_cache WHERE node_id=?1",
                params![node_id],
                |r| {
                    Ok(HashCacheRec {
                        node_id: r.get(0)?,
                        size: r.get(1)?,
                        sha256: r.get(2)?,
                        sha1: r.get(3)?,
                        md5: r.get(4)?,
                        computed_at: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn put_hash_cache(
        &self,
        node_id: i64,
        size: i64,
        sha256: &str,
        sha1: &str,
        md5: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO hash_cache(node_id, size, sha256, sha1, md5, computed_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![node_id, size, sha256, sha1, md5, now_secs()],
        )?;
        Ok(())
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

    #[allow(clippy::too_many_arguments)]
    pub fn add_volume(
        &self,
        source_id: i64,
        idx: i64,
        offset: i64,
        length: i64,
        fs_type: &str,
        label: Option<&str>,
        uuid: Option<&str>,
        name: Option<&str>,
        map_json: Option<&str>,
        luks_json: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO volume(source_id, idx, offset, length, fs_type, label, uuid, name, map_json, luks_json)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![source_id, idx, offset, length, fs_type, label, uuid, name, map_json, luks_json],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_volume_fs(
        &self,
        id: i64,
        fs_type: &str,
        label: Option<&str>,
        uuid: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE volume SET fs_type=?2, label=?3, uuid=?4 WHERE id=?1",
            params![id, fs_type, label, uuid],
        )?;
        Ok(())
    }

    pub fn set_volume_luks_json(&self, id: i64, luks_json: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE volume SET luks_json=?2 WHERE id=?1",
            params![id, luks_json],
        )?;
        Ok(())
    }

    /// Hapus semua node volume (dipakai sebelum re-index/unlock LUKS).
    pub fn clear_volume_nodes(&self, volume_id: i64) -> Result<()> {
        self.fts_clear_volume(volume_id)?;
        self.conn
            .execute("DELETE FROM node WHERE volume_id=?1", params![volume_id])?;
        Ok(())
    }

    /// Hapus satu source beserta seluruh data indeksnya (volume, node, FTS,
    /// tag/note/hash cache via FK cascade) dari case. File evidence asli tidak
    /// disentuh. Mengembalikan volume id yang dihapus untuk membersihkan kunci
    /// LUKS di memori. `None` kalau source tidak ada.
    pub fn delete_source(&self, source_id: i64) -> Result<Option<RemoveSourceInfo>> {
        let Some(_src) = self.source_by_id(source_id)? else {
            return Ok(None);
        };
        let volumes = self.volumes(source_id)?;
        let mut entries = 0i64;
        let mut volume_ids = Vec::with_capacity(volumes.len());
        for v in &volumes {
            entries += self.stats(v.id)?.total;
            volume_ids.push(v.id);
        }
        // FTS5 tidak punya FK cascade; bersihkan baris milik source ini dulu.
        self.conn.execute(
            "DELETE FROM node_fts WHERE rowid IN (
                SELECT n.id FROM node n JOIN volume v ON v.id = n.volume_id
                WHERE v.source_id = ?1
            )",
            params![source_id],
        )?;
        let removed = self
            .conn
            .execute("DELETE FROM source WHERE id=?1", params![source_id])?;
        if removed == 0 {
            return Ok(None);
        }
        self.artifact_clear()?;
        Ok(Some(RemoveSourceInfo {
            source_id,
            volumes: volume_ids,
            entries,
        }))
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
            "SELECT id, source_id, idx, offset, length, fs_type, label, uuid, name, map_json, luks_json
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
                uuid: r.get(7)?,
                name: r.get(8)?,
                map_json: r.get(9)?,
                luks_json: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn volume_by_id(&self, volume_id: i64) -> Result<Option<VolumeRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, source_id, idx, offset, length, fs_type, label, uuid, name, map_json, luks_json
             FROM volume WHERE id=?1",
        )?;
        let row = stmt
            .query_row(params![volume_id], |r| {
                Ok(VolumeRec {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    idx: r.get(2)?,
                    offset: r.get(3)?,
                    length: r.get(4)?,
                    fs_type: r.get(5)?,
                    label: r.get(6)?,
                    uuid: r.get(7)?,
                    name: r.get(8)?,
                    map_json: r.get(9)?,
                    luks_json: r.get(10)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    pub fn source_by_id(&self, source_id: i64) -> Result<Option<SourceRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, format, size, state, error, work_path FROM source WHERE id=?1",
        )?;
        let row = stmt
            .query_row(params![source_id], |r| {
                Ok(SourceRec {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    format: r.get(2)?,
                    size: r.get(3)?,
                    state: r.get(4)?,
                    error: r.get(5)?,
                    work_path: r.get(6)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    /// Lazy directory listing: hanya anak langsung dari satu direktori.
    pub fn list_dir(
        &self,
        volume_id: i64,
        parent_path: &str,
        limit: usize,
        deleted: Option<bool>,
    ) -> Result<Vec<NodeRec>> {
        let mut sql = format!("SELECT {NODE_COLS} FROM node WHERE volume_id=?1 AND parent_path=?2");
        if let Some(d) = deleted {
            sql.push_str(if d {
                " AND deleted=1"
            } else {
                " AND deleted=0"
            });
        }
        sql.push_str(" ORDER BY kind DESC, name COLLATE NOCASE LIMIT ?3");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![volume_id, parent_path, limit as i64], node_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Paged variant for MCP `list_tree`: order `name COLLATE NOCASE, id`.
    pub fn list_dir_page(
        &self,
        volume_id: i64,
        parent_path: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<NodeRec>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {NODE_COLS} FROM node WHERE volume_id=?1 AND parent_path=?2 AND deleted=0
             ORDER BY name COLLATE NOCASE, id LIMIT ?3 OFFSET ?4"
        ))?;
        let rows = stmt.query_map(
            params![volume_id, parent_path, limit as i64, offset as i64],
            node_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Paged name search (MCP `search` mode=name).
    pub fn search_name_page(
        &self,
        source_id: Option<i64>,
        volume_id: Option<i64>,
        needle: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ContentHit>> {
        let pat = format!("%{}%", needle);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT n.id, n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted, n.volume_id, v.source_id
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE (n.path LIKE ?1 ESCAPE '\\' OR n.name LIKE ?1 ESCAPE '\\')
               AND (?2 IS NULL OR v.source_id = ?2)
               AND (?3 IS NULL OR n.volume_id = ?3)
             ORDER BY n.path COLLATE NOCASE, n.id LIMIT ?4 OFFSET ?5"
        ))?;
        let rows = stmt.query_map(
            params![pat, source_id, volume_id, limit as i64, offset as i64],
            |r| {
                Ok(ContentHit {
                    node: node_from_row(r)?,
                    volume_id: r.get(14)?,
                    source_id: r.get(15)?,
                    snippet: String::new(),
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Paged content search with snippet (MCP `search` mode=content).
    pub fn search_content_page(
        &self,
        source_id: Option<i64>,
        volume_id: Option<i64>,
        match_query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ContentHit>> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted,
                    n.volume_id, v.source_id,
                    snippet(node_fts, 1, '[', ']', '…', 12)
             FROM node_fts
             JOIN node n ON n.id = node_fts.rowid
             JOIN volume v ON v.id = n.volume_id
             WHERE node_fts MATCH ?1
               AND (?2 IS NULL OR v.source_id = ?2)
               AND (?3 IS NULL OR n.volume_id = ?3)
             ORDER BY n.path COLLATE NOCASE, n.id LIMIT ?4 OFFSET ?5",
        )?;
        let rows = stmt.query_map(
            params![match_query, source_id, volume_id, limit as i64, offset as i64],
            |r| {
                Ok(ContentHit {
                    node: node_from_row(r)?,
                    volume_id: r.get(14)?,
                    source_id: r.get(15)?,
                    snippet: r.get(16)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Paged combined name+content search (MCP `search` mode=all), deduped by node.
    pub fn search_all_page(
        &self,
        source_id: Option<i64>,
        volume_id: Option<i64>,
        needle: &str,
        match_query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ContentHit>> {
        let pat = format!("%{}%", needle);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT n.id, n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted, n.volume_id, v.source_id
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.id IN (
               SELECT n2.id FROM node n2 JOIN volume v2 ON v2.id = n2.volume_id
               WHERE (n2.path LIKE ?1 ESCAPE '\\' OR n2.name LIKE ?1 ESCAPE '\\')
                 AND (?2 IS NULL OR v2.source_id = ?2)
                 AND (?3 IS NULL OR n2.volume_id = ?3)
               UNION
               SELECT node_fts.rowid FROM node_fts
               JOIN node n3 ON n3.id = node_fts.rowid
               JOIN volume v3 ON v3.id = n3.volume_id
               WHERE node_fts MATCH ?4
                 AND (?2 IS NULL OR v3.source_id = ?2)
                 AND (?3 IS NULL OR n3.volume_id = ?3)
             )
             ORDER BY n.path COLLATE NOCASE, n.id LIMIT ?5 OFFSET ?6"
        ))?;
        let rows = stmt.query_map(
            params![pat, source_id, volume_id, match_query, limit as i64, offset as i64],
            |r| {
                Ok(ContentHit {
                    node: node_from_row(r)?,
                    volume_id: r.get(14)?,
                    source_id: r.get(15)?,
                    snippet: String::new(),
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn find_path(&self, volume_id: i64, path: &str) -> Result<Option<NodeRec>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {NODE_COLS} FROM node WHERE volume_id=?1 AND path=?2 LIMIT 1"
        ))?;
        let row = stmt
            .query_row(params![volume_id, path], node_from_row)
            .optional()?;
        Ok(row)
    }

    /// Pencarian nama/path (M0: substring; M2 pindah ke FTS5).
    pub fn search_paths(&self, volume_id: i64, needle: &str, limit: usize) -> Result<Vec<NodeRec>> {
        let pat = format!("%{}%", needle);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {NODE_COLS} FROM node WHERE volume_id=?1 AND path LIKE ?2 ESCAPE '\\'
             ORDER BY size DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![volume_id, pat, limit as i64], node_from_row)?;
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

    pub fn node_by_id(&self, id: i64) -> Result<Option<NodeRec>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {NODE_COLS} FROM node WHERE id=?1"))?;
        let row = stmt.query_row(params![id], node_from_row).optional()?;
        Ok(row)
    }

    pub fn nodes_for_volume(&self, volume_id: i64) -> Result<Vec<NodeRec>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {NODE_COLS} FROM node WHERE volume_id=?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![volume_id], node_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---------- FTS5 isi file ----------

    pub fn fts_clear_volume(&self, volume_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM node_fts WHERE rowid IN (SELECT id FROM node WHERE volume_id=?1)",
            params![volume_id],
        )?;
        Ok(())
    }

    pub fn fts_upsert(&self, node_id: i64, path: &str, content: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO node_fts(rowid, path, content) VALUES(?1, ?2, ?3)",
            params![node_id, path, content],
        )?;
        Ok(())
    }

    pub fn fts_count(&self, volume_id: i64) -> Result<i64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM node_fts JOIN node n ON n.id = node_fts.rowid WHERE n.volume_id=?1",
            params![volume_id],
            |r| r.get(0),
        )?;
        Ok(n)
    }

    pub fn search_content(
        &self,
        volume_id: Option<i64>,
        match_query: &str,
        limit: usize,
    ) -> Result<Vec<ContentHit>> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted,
                    n.volume_id, v.source_id,
                    snippet(node_fts, 1, '[', ']', '…', 12)
             FROM node_fts
             JOIN node n ON n.id = node_fts.rowid
             JOIN volume v ON v.id = n.volume_id
             WHERE node_fts MATCH ?1 AND (?2 IS NULL OR n.volume_id = ?2)
             ORDER BY bm25(node_fts)
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![match_query, volume_id, limit as i64], |r| {
            Ok(ContentHit {
                node: node_from_row(r)?,
                volume_id: r.get(14)?,
                source_id: r.get(15)?,
                snippet: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---------- Timeline ----------

    pub fn timeline(
        &self,
        volume_id: Option<i64>,
        from: i64,
        to: i64,
        include_dirs: bool,
        include_deleted: bool,
        limit: usize,
    ) -> Result<Vec<TimelineRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.volume_id, v.source_id, v.idx, v.name,
                    n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.mtime >= ?1 AND n.mtime <= ?2
               AND (?3 IS NULL OR n.volume_id = ?3)
               AND (?4 = 1 OR n.kind = 1)
               AND (?5 = 1 OR n.deleted = 0)
               AND n.mtime > 0
             ORDER BY n.mtime DESC, n.id DESC
             LIMIT ?6",
        )?;
        let rows = stmt.query_map(
            params![
                from,
                to,
                volume_id,
                include_dirs as i64,
                include_deleted as i64,
                limit as i64
            ],
            |r| {
                Ok(TimelineRow {
                    id: r.get(0)?,
                    volume_id: r.get(1)?,
                    source_id: r.get(2)?,
                    vol_idx: r.get(3)?,
                    vol_name: r.get(4)?,
                    inode: r.get(5)?,
                    name: r.get(6)?,
                    path: r.get(7)?,
                    kind: r.get(8)?,
                    size: r.get(9)?,
                    mode: r.get(10)?,
                    uid: r.get(11)?,
                    gid: r.get(12)?,
                    atime: r.get(13)?,
                    mtime: r.get(14)?,
                    ctime: r.get(15)?,
                    crtime: r.get(16)?,
                    deleted: r.get::<_, i64>(17)? != 0,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Paged timeline query for MCP `timeline`; order `mtime DESC, node_id DESC`.
    pub fn timeline_page(
        &self,
        source_id: Option<i64>,
        volume_id: Option<i64>,
        from: i64,
        to: i64,
        include_deleted: bool,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<TimelineRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.volume_id, v.source_id, v.idx, v.name,
                    n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.mtime >= ?1 AND n.mtime <= ?2
               AND (?3 IS NULL OR v.source_id = ?3)
               AND (?4 IS NULL OR n.volume_id = ?4)
               AND n.kind = 1
               AND (?5 = 1 OR n.deleted = 0)
               AND n.mtime > 0
             ORDER BY n.mtime DESC, n.id DESC
             LIMIT ?6 OFFSET ?7",
        )?;
        let rows = stmt.query_map(
            params![
                from,
                to,
                source_id,
                volume_id,
                include_deleted as i64,
                limit as i64,
                offset as i64
            ],
            |r| {
                Ok(TimelineRow {
                    id: r.get(0)?,
                    volume_id: r.get(1)?,
                    source_id: r.get(2)?,
                    vol_idx: r.get(3)?,
                    vol_name: r.get(4)?,
                    inode: r.get(5)?,
                    name: r.get(6)?,
                    path: r.get(7)?,
                    kind: r.get(8)?,
                    size: r.get(9)?,
                    mode: r.get(10)?,
                    uid: r.get(11)?,
                    gid: r.get(12)?,
                    atime: r.get(13)?,
                    mtime: r.get(14)?,
                    ctime: r.get(15)?,
                    crtime: r.get(16)?,
                    deleted: r.get::<_, i64>(17)? != 0,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Daftar file terhapus (`node.deleted=1`, kind=1) lintas source untuk
    /// Artifacts > Deleted (M10). `q` mencocokkan path atau nama file
    /// case-insensitive. Mengembalikan (total, halaman baris).
    pub fn deleted_files(
        &self,
        source_id: Option<i64>,
        q: Option<&str>,
        limit: usize,
    ) -> Result<(i64, Vec<DeletedRow>)> {
        self.deleted_files_page(source_id, q, limit, 0)
    }

    /// Paged deleted files for MCP `list_artifacts(type=deleted)`.
    pub fn deleted_files_page(
        &self,
        source_id: Option<i64>,
        q: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<(i64, Vec<DeletedRow>)> {
        let pat = q
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", s.to_ascii_lowercase()));
        let limit = limit.clamp(1, 5000);
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*)
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.deleted=1 AND n.kind=1
               AND (?1 IS NULL OR v.source_id = ?1)
               AND (?2 IS NULL OR lower(n.path) LIKE ?2 OR lower(n.name) LIKE ?2)",
            params![source_id, pat],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.inode, n.name, n.path, n.kind, n.size, n.mode, n.uid, n.gid,
                    n.atime, n.mtime, n.ctime, n.crtime, n.deleted,
                    n.volume_id, v.source_id, v.fs_type, v.label
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.deleted=1 AND n.kind=1
               AND (?1 IS NULL OR v.source_id = ?1)
               AND (?2 IS NULL OR lower(n.path) LIKE ?2 OR lower(n.name) LIKE ?2)
             ORDER BY n.mtime DESC, n.id DESC
             LIMIT ?3 OFFSET ?4",
        )?;
        let rows = stmt.query_map(params![source_id, pat, limit as i64, offset as i64], |r| {
            Ok(DeletedRow {
                node: NodeRec {
                    id: r.get(0)?,
                    inode: r.get(1)?,
                    name: r.get(2)?,
                    path: r.get(3)?,
                    kind: r.get(4)?,
                    size: r.get(5)?,
                    mode: r.get(6)?,
                    uid: r.get(7)?,
                    gid: r.get(8)?,
                    atime: r.get(9)?,
                    mtime: r.get(10)?,
                    ctime: r.get(11)?,
                    crtime: r.get(12)?,
                    deleted: r.get::<_, i64>(13)? != 0,
                },
                volume_id: r.get(14)?,
                source_id: r.get(15)?,
                fs_type: r.get(16)?,
                volume_label: r.get(17)?,
            })
        })?;
        Ok((total, rows.collect::<rusqlite::Result<Vec<_>>>()?))
    }

    /// Rentang mtime file (kind=1, mtime>0) untuk report.
    pub fn timeline_range(&self) -> Result<(Option<i64>, Option<i64>, i64)> {
        let row = self.conn.query_row(
            "SELECT MIN(mtime), MAX(mtime), COUNT(*) FROM node WHERE kind=1 AND mtime > 0",
            [],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )?;
        Ok(row)
    }

    // ---------- Tag ----------

    pub fn add_tag(&self, node_id: i64, label: &str) -> Result<i64> {
        let label = label.trim();
        self.conn.execute(
            "INSERT OR IGNORE INTO tag(node_id, label, created_at) VALUES(?1, ?2, ?3)",
            params![node_id, label, now_secs()],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM tag WHERE node_id=?1 AND label=?2",
            params![node_id, label],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    pub fn remove_tag(&self, node_id: i64, label: &str) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM tag WHERE node_id=?1 AND label=?2",
            params![node_id, label.trim()],
        )?;
        Ok(n)
    }

    pub fn remove_tag_by_id(&self, id: i64) -> Result<usize> {
        let n = self
            .conn
            .execute("DELETE FROM tag WHERE id=?1", params![id])?;
        Ok(n)
    }

    fn tag_select(
        &self,
        where_clause: &str,
        limit: Option<i64>,
        p: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<TagView>> {
        let lim = match limit {
            Some(n) => format!(" LIMIT {n}"),
            None => String::new(),
        };
        let sql = format!(
            "SELECT t.id, t.node_id, t.label, t.created_at, n.path, n.name, n.volume_id, v.source_id, n.deleted
             FROM tag t JOIN node n ON n.id = t.node_id JOIN volume v ON v.id = n.volume_id
             {where_clause} ORDER BY t.label COLLATE NOCASE, n.path{lim}"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(p, |r| {
            Ok(TagView {
                id: r.get(0)?,
                node_id: r.get(1)?,
                label: r.get(2)?,
                created_at: r.get(3)?,
                path: r.get(4)?,
                name: r.get(5)?,
                volume_id: r.get(6)?,
                source_id: r.get(7)?,
                deleted: r.get::<_, i64>(8)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn tags_for_node(&self, node_id: i64) -> Result<Vec<TagView>> {
        self.tag_select("WHERE t.node_id = ?1", None, &[&node_id])
    }

    pub fn all_tags(&self) -> Result<Vec<TagView>> {
        self.tag_select("", None, &[])
    }

    pub fn nodes_by_tag(&self, label: &str, limit: usize) -> Result<Vec<TagView>> {
        self.tag_select("WHERE t.label = ?1", Some(limit as i64), &[&label.trim()])
    }

    // ---------- Analyst notes (M9) ----------

    pub fn notes_for_node(&self, node_id: i64) -> Result<Vec<NoteRec>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, body, created_at, updated_at FROM note WHERE node_id=?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![node_id], |r| {
            Ok(NoteRec {
                id: r.get(0)?,
                node_id: r.get(1)?,
                body: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn note_select(&self, where_clause: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<NoteView>> {
        let sql = format!(
            "SELECT t.id, t.node_id, t.body, t.created_at, t.updated_at, n.path, n.name, n.volume_id, v.source_id, n.deleted
             FROM note t JOIN node n ON n.id = t.node_id JOIN volume v ON v.id = n.volume_id
             {where_clause} ORDER BY t.updated_at DESC, t.id DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(p, |r| {
            Ok(NoteView {
                id: r.get(0)?,
                node_id: r.get(1)?,
                body: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
                path: r.get(5)?,
                name: r.get(6)?,
                volume_id: r.get(7)?,
                source_id: r.get(8)?,
                deleted: r.get::<_, i64>(9)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn all_notes(&self) -> Result<Vec<NoteView>> {
        self.note_select("", &[])
    }

    pub fn add_note(&self, node_id: i64, body: &str) -> Result<i64> {
        let now = now_secs();
        self.conn.execute(
            "INSERT INTO note(node_id, body, created_at, updated_at) VALUES(?1, ?2, ?3, ?3)",
            params![node_id, body, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_note(&self, id: i64, body: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE note SET body=?2, updated_at=?3 WHERE id=?1",
            params![id, body, now_secs()],
        )?;
        Ok(n > 0)
    }

    pub fn delete_note(&self, id: i64) -> Result<usize> {
        let n = self.conn.execute("DELETE FROM note WHERE id=?1", params![id])?;
        Ok(n)
    }

    /// Cari catatan (body atau path) untuk pencarian teks case-wide.
    pub fn search_notes(&self, needle: &str, limit: usize) -> Result<Vec<NoteView>> {
        let pat = format!("%{}%", needle);
        self.note_select(
            "WHERE t.body LIKE ?1 OR n.path LIKE ?1",
            &[&pat],
        )
        .map(|mut v| {
            v.truncate(limit);
            v
        })
    }

    // ---------- Artifact cache (M9) ----------

    pub fn artifact_get(&self, kind: &str, sig: &str) -> Result<Option<String>> {
        let row = self
            .conn
            .query_row(
                "SELECT data FROM artifact_cache WHERE kind=?1 AND sig=?2",
                params![kind, sig],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(row)
    }

    pub fn artifact_put(&self, kind: &str, sig: &str, data: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO artifact_cache(kind, sig, data, created_at) VALUES(?1,?2,?3,?4)",
            params![kind, sig, data, now_secs()],
        )?;
        Ok(())
    }

    pub fn artifact_clear(&self) -> Result<()> {
        self.conn.execute("DELETE FROM artifact_cache", [])?;
        Ok(())
    }

    /// Signature ringan data case (dipakai untuk invalidasi cache artefak).
    pub fn artifact_sig(&self) -> Result<String> {
        let row = self.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM source), (SELECT COALESCE(SUM(id),0) FROM source),
                    (SELECT COUNT(*) FROM node), (SELECT COALESCE(SUM(id),0) FROM node),
                    (SELECT COUNT(*) FROM volume WHERE fs_type != 'luks')",
            [],
            |r| {
                Ok(format!(
                    "{}:{}:{}:{}:{}",
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?
                ))
            },
        )?;
        Ok(row)
    }
}

const NODE_COLS: &str = "id, inode, name, path, kind, size, mode, uid, gid, atime, mtime, ctime, crtime, deleted";

fn node_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NodeRec> {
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
        atime: r.get(9)?,
        mtime: r.get(10)?,
        ctime: r.get(11)?,
        crtime: r.get(12)?,
        deleted: r.get::<_, i64>(13)? != 0,
    })
}

fn ensure_column(conn: &Connection, table: &str, col: &str, decl: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut exists = false;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for n in rows {
        if n? == col {
            exists = true;
            break;
        }
    }
    if !exists {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])?;
    }
    Ok(())
}

/// Ubah input pengguna menjadi query FTS5 yang aman: tiap token dikutip
/// (frasa), digabung AND implisit.
pub fn fts_query(raw: &str) -> String {
    let mut parts = Vec::new();
    for tok in raw.split_whitespace() {
        let clean: String = tok
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if clean.is_empty() {
            continue;
        }
        parts.push(format!("\"{}\"", clean.replace('"', "\"\"")));
    }
    if parts.is_empty() {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        parts.join(" AND ")
    }
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
