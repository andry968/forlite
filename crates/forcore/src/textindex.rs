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

/// Deteksi encoding UTF-16: BOM atau pola NUL berselang. Mengembalikan
/// (little_endian, byte_yang_dilewati) atau None untuk teks 8-bit/biner.
pub fn utf16_encoding(b: &[u8]) -> Option<(bool, usize)> {
    if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xFE {
        return Some((true, 2));
    }
    if b.len() >= 4 && b[0] == 0xFE && b[1] == 0xFF {
        return Some((false, 2));
    }
    let head = &b[..b.len().min(4096)];
    let units = head.len() / 2;
    if units < 4 {
        return None;
    }
    let mut even_zero = 0usize;
    let mut odd_zero = 0usize;
    for i in 0..units {
        if head[i * 2] == 0 {
            even_zero += 1;
        }
        if head[i * 2 + 1] == 0 {
            odd_zero += 1;
        }
    }
    // UTF-16LE ASCII: byte genap berisi karakter, byte ganjil NUL.
    if odd_zero * 10 >= units * 3 && even_zero * 100 <= units * 5 {
        return Some((true, 0));
    }
    if even_zero * 10 >= units * 3 && odd_zero * 100 <= units * 5 {
        return Some((false, 0));
    }
    None
}

fn utf16_to_string(b: &[u8], le: bool, skip: usize) -> String {
    let body = &b[skip.min(b.len())..];
    let mut units = Vec::with_capacity(body.len() / 2);
    for c in body.chunks_exact(2) {
        units.push(if le {
            u16::from_le_bytes([c[0], c[1]])
        } else {
            u16::from_be_bytes([c[0], c[1]])
        });
    }
    String::from_utf16_lossy(&units)
}

/// Deteksi teks sederhana: tanpa NUL, rasio karakter cetak tinggi.
/// Teks UTF-16 (BOM atau NUL berselang) juga dikenali.
pub fn looks_text(b: &[u8]) -> bool {
    if b.is_empty() {
        return false;
    }
    if let Some((le, skip)) = utf16_encoding(b) {
        let body = &b[skip.min(b.len())..];
        let mut total = 0usize;
        let mut printable = 0usize;
        for c in body.chunks_exact(2) {
            let u = if le {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            };
            if u == 0 || u == 0xFFFF {
                continue;
            }
            total += 1;
            if u == b'\n' as u16
                || u == b'\r' as u16
                || u == b'\t' as u16
                || (0x20..0x7f).contains(&u)
                || u >= 0xA0
            {
                printable += 1;
            }
        }
        return total > 0 && printable * 100 / total >= 90;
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
    let raw = match utf16_encoding(b) {
        Some((le, skip)) => utf16_to_string(b, le, skip),
        None => String::from_utf8_lossy(b).into_owned(),
    };
    raw.chars()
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
        "ntfs" => match crate::ntfs::Ntfs::open(view.clone()) {
            Ok(fs) => {
                for n in &candidates {
                    if let Ok(data) = fs.read_file(n.inode, MAX_READ) {
                        contents.insert(n.id, data);
                    }
                }
            }
            Err(e) => eprintln!("ftsfull: failed to open ntfs: {e:#}"),
        },
        "fat" => match crate::fat::Fat::open(view.clone()) {
            Ok(fs) => {
                for n in &candidates {
                    if let Ok(data) = fs.read_file(n.inode, n.size.max(0) as u64, MAX_READ) {
                        contents.insert(n.id, data);
                    }
                }
            }
            Err(e) => eprintln!("ftsfull: failed to open fat: {e:#}"),
        },
        "exfat" => match crate::exfat::Exfat::open(view.clone()) {
            Ok(fs) => {
                for n in &candidates {
                    if let Ok(data) = fs.read_file(n.inode, n.size.max(0) as u64, MAX_READ) {
                        contents.insert(n.id, data);
                    }
                }
            }
            Err(e) => eprintln!("ftsfull: failed to open exfat: {e:#}"),
        },
        _ => {
            // Other filesystems: TSK only for non-LUKS volumes (needs raw/offset).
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

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(s: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    fn utf16be(s: &str) -> Vec<u8> {
        let mut v = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_be_bytes());
        }
        v
    }

    #[test]
    fn utf16_bom_and_no_bom() {
        let le = utf16le("hello flag{win_text}\r\n");
        assert!(looks_text(&le));
        assert_eq!(to_text(&le), "hello flag{win_text}\r\n");
        let be = utf16be("hello flag{win_text}\n");
        assert!(looks_text(&be));
        assert_eq!(to_text(&be), "hello flag{win_text}\n");
        // Tanpa BOM: NUL berselang di byte ganjil.
        let mut no_bom = Vec::new();
        for u in "no bom text here".encode_utf16() {
            no_bom.extend_from_slice(&u.to_le_bytes());
        }
        assert!(looks_text(&no_bom));
        assert_eq!(to_text(&no_bom), "no bom text here");
    }

    #[test]
    fn utf16_rejects_binary() {
        let bin: Vec<u8> = (0..512u32).map(|i| (i * 131 % 251) as u8).collect();
        assert!(!looks_text(&bin));
        let some_nul = [0x01u8, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert!(!looks_text(&some_nul));
    }
}
