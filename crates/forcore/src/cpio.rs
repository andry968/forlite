//! Reader cpio newc/crc (format initramfs Linux), termasuk yang dikompresi
//! gzip/xz/zstd. File system cpio dibaca sebagai satu volume datar.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::db::{Db, KIND_DIR, KIND_FILE, KIND_LINK, KIND_OTHER};
use crate::index::IndexStats;
use crate::view::View;

const MAX_STREAM: usize = 512 << 20;

struct RawEntry {
    ino: u32,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: i64,
    size: usize,
    name: String,
    data_off: usize,
}

fn hex(b: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(b).ok()?;
    u64::from_str_radix(s.trim(), 16).ok()
}

fn has_magic(b: &[u8]) -> bool {
    b.len() >= 6 && (&b[..6] == b"070701" || &b[..6] == b"070702")
}

/// True kalau view berisi arsip cpio, mentah atau terkompresi (initramfs).
pub fn looks_like(view: &View<'_>) -> bool {
    let n = (view.size as usize).min(256 * 1024).max(16);
    let mut head = vec![0u8; n.min(view.size as usize)];
    if head.len() < 6 || view.read_exact(0, &mut head).is_err() {
        return false;
    }
    if has_magic(&head) {
        return true;
    }
    if let Some(prefix) = crate::compress::decompress_prefix(&head, 6) {
        if has_magic(&prefix) {
            return true;
        }
    }
    false
}

fn load_stream(view: &View<'_>) -> Result<Vec<u8>> {
    if view.size as usize > MAX_STREAM {
        bail!("cpio: volume {} byte terlalu besar", view.size);
    }
    let mut data = vec![0u8; view.size as usize];
    view.read_exact(0, &mut data).context("cpio: gagal membaca volume")?;
    if has_magic(&data) {
        return Ok(data);
    }
    if let Some(dec) = crate::compress::stream_auto(&data, MAX_STREAM)? {
        if has_magic(&dec) {
            return Ok(dec);
        }
    }
    bail!("cpio: magic tidak dikenali")
}

fn parse(data: &[u8]) -> Result<Vec<RawEntry>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        if pos + 110 > data.len() {
            break;
        }
        let h = &data[pos..pos + 110];
        if !has_magic(h) {
            bail!("cpio: header rusak di offset {pos}");
        }
        let get = |a: usize, b: usize| -> Result<u64> {
            hex(&h[a..b]).with_context(|| format!("cpio: field hex rusak di offset {pos}"))
        };
        let ino = get(6, 14)? as u32;
        let mode = get(14, 22)? as u32;
        let uid = get(22, 30)? as u32;
        let gid = get(30, 38)? as u32;
        let mtime = get(46, 54)? as i64;
        let size = get(54, 62)? as usize;
        let namesize = get(94, 102)? as usize;
        if namesize == 0 || pos + 110 + namesize > data.len() {
            bail!("cpio: namesize tidak valid di offset {pos}");
        }
        let name_raw = &data[pos + 110..pos + 110 + namesize];
        let name_end = name_raw.iter().position(|&c| c == 0).unwrap_or(name_raw.len());
        let name = String::from_utf8_lossy(&name_raw[..name_end]).to_string();
        let data_off = (pos + 110 + namesize + 3) & !3;
        if name == "TRAILER!!!" {
            break;
        }
        if data_off + size > data.len() {
            bail!("cpio: data terpotong untuk {name}");
        }
        out.push(RawEntry {
            ino,
            mode,
            uid,
            gid,
            mtime,
            size,
            name,
            data_off,
        });
        pos = (data_off + size + 3) & !3;
    }
    // Hardlink: entri berukuran 0 berbagi data dengan entri lain ber-inode sama.
    let mut by_ino: HashMap<u32, (usize, usize)> = HashMap::new();
    for e in &out {
        if e.size > 0 {
            by_ino.insert(e.ino, (e.data_off, e.size));
        }
    }
    for e in out.iter_mut() {
        if e.size == 0 && e.mode & 0xF000 == 0x8000 {
            if let Some(&(off, sz)) = by_ino.get(&e.ino) {
                e.data_off = off;
                e.size = sz;
            }
        }
    }
    Ok(out)
}

fn classify(mode: u32) -> u8 {
    match mode & 0xF000 {
        0x4000 => KIND_DIR,
        0x8000 => KIND_FILE,
        0xA000 => KIND_LINK,
        _ => KIND_OTHER,
    }
}

fn clean_name(raw: &str) -> Option<Vec<String>> {
    let mut s = raw.trim_start_matches("./").trim_start_matches('/').to_string();
    while s.ends_with('/') {
        s.pop();
    }
    if s.is_empty() || s == "." {
        return None;
    }
    let mut parts = Vec::new();
    for c in s.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c == ".." {
            return None;
        }
        parts.push(c.to_string());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

pub fn index_cpio(db: &mut Db, volume_id: i64, view: View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let data = load_stream(&view)?;
    let entries = parse(&data)?;
    let mut stats = IndexStats::default();
    let now = crate::db::now_secs();
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,?11,?11,0)",
        )?;
        let mut dirs: HashSet<String> = HashSet::new();
        let mut seen: HashSet<String> = HashSet::new();

        // Root.
        stmt.execute(rusqlite::params![
            volume_id, 0i64, "", "/", "/", KIND_DIR, 0i64, 0o755i64, 0i64, 0i64, now
        ])?;
        dirs.insert("/".to_string());
        seen.insert("/".to_string());
        stats.entries += 1;
        stats.dirs += 1;

        for e in &entries {
            let Some(parts) = clean_name(&e.name) else {
                continue;
            };
            let kind = classify(e.mode);
            // Buat direktori induk yang belum muncul di arsip.
            let mut acc = String::new();
            for (i, part) in parts.iter().enumerate() {
                let parent = if acc.is_empty() { "/".to_string() } else { acc.clone() };
                let path = format!("{}/{}", acc, part);
                let is_last = i + 1 == parts.len();
                if !is_last || kind == KIND_DIR {
                    if dirs.insert(path.clone()) && seen.insert(path.clone()) {
                        stmt.execute(rusqlite::params![
                            volume_id, 0i64, parent, path, part, KIND_DIR, 0i64,
                            0o755i64, e.uid as i64, e.gid as i64, e.mtime
                        ])?;
                        stats.entries += 1;
                        stats.dirs += 1;
                    }
                    acc = path;
                    continue;
                }
                let path = format!("{}/{}", acc, part);
                if !seen.insert(path.clone()) {
                    break;
                }
                let size = if kind == KIND_DIR { 0 } else { e.size as i64 };
                stmt.execute(rusqlite::params![
                    volume_id,
                    e.data_off as i64,
                    parent,
                    path,
                    part,
                    kind,
                    size,
                    (e.mode & 0xFFF) as i64,
                    e.uid as i64,
                    e.gid as i64,
                    e.mtime
                ])?;
                stats.entries += 1;
                match kind {
                    KIND_DIR => stats.dirs += 1,
                    KIND_FILE => stats.files += 1,
                    _ => {}
                }
            }
        }
    }
    tx.commit()?;
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}

/// Baca isi file cpio: `inode` di DB adalah offset data di dalam stream
/// (setelah dekompresi). Parse ulang header untuk tahu ukuran persisnya.
pub fn read_node(view: &View<'_>, inode: i64, max: usize) -> Result<Vec<u8>> {
    let data = load_stream(view)?;
    let off = inode as usize;
    let entries = parse(&data)?;
    if let Some(e) = entries.iter().find(|e| e.data_off == off) {
        let n = e.size.min(max).min(data.len().saturating_sub(off));
        return Ok(data[off..off + n].to_vec());
    }
    // Symlink/cpio target: offset menunjuk data; kalau tidak ketemu, coba
    // potong langsung berdasarkan max.
    if off < data.len() {
        let n = max.min(data.len() - off);
        return Ok(data[off..off + n].to_vec());
    }
    Ok(Vec::new())
}

/// Baca isi beberapa file sekaligus dari satu stream cpio (dekompresi sekali).
pub fn read_many(
    view: &View<'_>,
    offsets: &HashSet<i64>,
    max: usize,
) -> Result<HashMap<i64, Vec<u8>>> {
    let data = load_stream(view)?;
    let entries = parse(&data)?;
    let mut out = HashMap::new();
    for e in entries {
        let off = e.data_off as i64;
        if !offsets.contains(&off) {
            continue;
        }
        let start = e.data_off.min(data.len());
        let n = e.size.min(max).min(data.len() - start);
        out.insert(off, data[start..start + n].to_vec());
    }
    Ok(out)
}
