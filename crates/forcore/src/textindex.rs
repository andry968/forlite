//! Ekstraksi teks dari file di dalam volume lalu indeks ke FTS5.
//!
//! Hanya file reguler yang isinya terlihat seperti teks (tanpa NUL, sebagian
//! besar karakter cetak) yang diindeks. Ukuran yang dibaca dibatasi supaya
//! tetap ringan; file biner (arsip, executable, gambar) dilewati.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::Result;

use crate::db::{Db, NodeRec, SourceRec, VolumeRec, KIND_FILE};
use crate::ext4::Ext4;
use crate::ops;
use crate::squashfs::SquashFs;
use crate::view::View;

#[derive(Debug, Default, Clone)]
pub struct FtsStats {
    pub files_indexed: u64,
    pub bytes: u64,
    pub elapsed_ms: u128,
}

/// Batas ukuran file yang dibaca untuk ekstraksi teks (byte).
pub const MAX_READ: usize = 256 * 1024;
/// File lebih besar dari ini tidak diindeks isinya.
pub const MAX_FILE_SIZE: i64 = 8 * 1024 * 1024;

/// Deteksi teks sederhana: tanpa NUL, rasio karakter cetak tinggi.
pub fn looks_text(b: &[u8]) -> bool {
    if b.is_empty() {
        return false;
    }
    let head = &b[..b.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    let mut printable = 0usize;
    for &c in head {
        if c == b'\n' || c == b'\r' || c == b'\t' || (0x20..0x7f).contains(&c) || c >= 0x80 {
            printable += 1;
        }
    }
    printable * 100 / head.len() >= 90
}

fn to_text(b: &[u8]) -> String {
    // Buang byte kontrol yang tidak perlu supaya FTS tidak tercemar.
    let s = String::from_utf8_lossy(b);
    s.chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' || !c.is_control() {
                c
            } else {
                ' '
            }
        })
        .collect()
}

/// Indeks isi teks seluruh file di satu volume ke `node_fts`.
/// `view` harus view volume yang sudah siap baca (plain atau terdekripsi LUKS).
pub fn index_volume_text(
    db: &mut Db,
    view: &View<'_>,
    src: &SourceRec,
    vol: &VolumeRec,
) -> Result<FtsStats> {
    let t0 = Instant::now();
    let mut stats = FtsStats::default();
    db.fts_clear_volume(vol.id)?;

    let nodes = db.nodes_for_volume(vol.id)?;
    let candidates: Vec<NodeRec> = nodes
        .into_iter()
        .filter(|n| n.kind == KIND_FILE && n.size > 0 && n.size <= MAX_FILE_SIZE)
        .collect();
    if candidates.is_empty() {
        return Ok(stats);
    }

    // Ambil konten per filesystem. Untuk ext/squashfs/cpio buka reader sekali.
    let mut contents: HashMap<i64, Vec<u8>> = HashMap::new();
    match vol.fs_type.as_str() {
        "ext" => {
            let fs = Ext4::open(view.clone())?;
            for n in &candidates {
                if let Ok(data) = fs.read_file_by_ino(n.inode as u32, MAX_READ) {
                    contents.insert(n.id, data);
                }
            }
        }
        "squashfs" => {
            let fs = SquashFs::open(view.clone())?;
            let inos: HashSet<u32> = candidates.iter().map(|n| n.inode as u32).collect();
            let got = crate::squashfs::read_many(&view, &inos, MAX_READ)?;
            for n in &candidates {
                if let Some(data) = got.get(&(n.inode as u32)) {
                    contents.insert(n.id, data.clone());
                }
            }
            let _ = fs;
        }
        "cpio" => {
            let offs: HashSet<i64> = candidates.iter().map(|n| n.inode).collect();
            let got = crate::cpio::read_many(view, &offs, MAX_READ)?;
            for n in &candidates {
                if let Some(data) = got.get(&n.inode) {
                    contents.insert(n.id, data.clone());
                }
            }
        }
        _ => {
            // NTFS/FAT lewat TSK hanya untuk volume non-LUKS (butuh raw/offset).
            if vol.luks_meta().is_none() {
                for n in &candidates {
                    if let Ok(data) =
                        ops::icat_head(src.work(), vol.offset as u64 / 512, n.inode, MAX_READ)
                    {
                        contents.insert(n.id, data);
                    }
                }
            }
        }
    }

    let mut rows: Vec<(i64, String, String)> = Vec::new();
    for n in &candidates {
        let Some(data) = contents.get(&n.id) else {
            continue;
        };
        if !looks_text(data) {
            continue;
        }
        stats.files_indexed += 1;
        stats.bytes += data.len() as u64;
        rows.push((n.id, n.path.clone(), to_text(data)));
    }

    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO node_fts(rowid, path, content) VALUES(?1, ?2, ?3)",
        )?;
        for (id, path, content) in &rows {
            stmt.execute(rusqlite::params![id, path, content])?;
        }
    }
    tx.commit()?;
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}
