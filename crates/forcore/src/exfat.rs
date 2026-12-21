//! Native exFAT reader: directory entries, FAT/contiguous chains, deleted files.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::db::{Db, KIND_DIR, KIND_FILE};
use crate::index::IndexStats;
use crate::view::View;

#[derive(Debug, Clone)]
pub struct ExfatEntry {
    pub inode: i64,
    pub parent_path: String,
    pub path: String,
    pub name: String,
    pub kind: u8,
    pub size: i64,
    pub mode: i64,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub deleted: bool,
}

pub struct Exfat<'a> {
    view: View<'a>,
    cluster_size: u64,
    heap_off: u64,
    fat: Vec<u32>,
    max_cluster: u32,
    root_cluster: u32,
    label: Option<String>,
}

fn le16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn le64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

fn utf16(b: &[u8]) -> String {
    let mut units = Vec::with_capacity(b.len() / 2);
    for c in b.chunks_exact(2) {
        let u = u16::from_le_bytes([c[0], c[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

/// exFAT packed timestamp: year-1980, month, day, hour, minute, sec/2.
fn exfat_time(t: u32) -> i64 {
    if t == 0 {
        return 0;
    }
    let year = 1980 + ((t >> 25) & 0x7F) as i64;
    let month = ((t >> 21) & 0x0F) as i64;
    let day = ((t >> 16) & 0x1F) as i64;
    let hour = ((t >> 11) & 0x1F) as i64;
    let min = ((t >> 5) & 0x3F) as i64;
    let sec = ((t & 0x1F) * 2) as i64;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return 0;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86400 + hour * 3600 + min * 60 + sec
}

pub fn probe_label(boot: &[u8]) -> Option<String> {
    let _ = boot;
    None
}

fn encode_inode(cluster: u32, no_fat_chain: bool) -> i64 {
    ((cluster as i64) << 1) | if no_fat_chain { 1 } else { 0 }
}

fn decode_inode(ino: i64) -> (u32, bool) {
    let v = ino.max(0) as u64;
    ((v >> 1) as u32, v & 1 != 0)
}

impl<'a> Exfat<'a> {
    pub fn open(view: View<'a>) -> Result<Self> {
        let mut boot = [0u8; 512];
        view.read_exact(0, &mut boot).context("exfat: failed to read boot sector")?;
        if &boot[3..11] != b"EXFAT   " {
            bail!("exfat: bad OEM signature");
        }
        let bps = 1u64 << boot[108];
        let spc = 1u64 << boot[109];
        if bps < 512 || bps > 4096 || spc == 0 || spc > 128 {
            bail!("exfat: invalid sector/cluster geometry");
        }
        let volume_length = le64(&boot, 72);
        let fat_offset = le32(&boot, 80) as u64;
        let fat_length = le32(&boot, 84) as u64;
        let heap_offset = le32(&boot, 88) as u64;
        let cluster_count = le32(&boot, 92) as u64;
        let root_cluster = le32(&boot, 96);
        let num_fats = boot[110] as u64;
        if fat_offset == 0 || fat_length == 0 || cluster_count == 0 || root_cluster < 2 {
            bail!("exfat: invalid boot sector fields");
        }
        if num_fats > 2 || heap_offset >= volume_length {
            bail!("exfat: unsupported layout");
        }
        let fat_bytes = fat_length
            .checked_mul(bps)
            .context("exfat: FAT size overflow")?;
        if fat_bytes > 512 * 1024 * 1024 {
            bail!("exfat: FAT is too large");
        }
        let mut raw = vec![0u8; fat_bytes as usize];
        view.read_exact(fat_offset * bps, &mut raw)
            .context("exfat: failed to read FAT")?;
        let mut fat = Vec::with_capacity((cluster_count + 2) as usize);
        for c in raw.chunks_exact(4) {
            fat.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]) & 0xFFFF_FFFF);
            if fat.len() >= cluster_count as usize + 2 {
                break;
            }
        }
        let mut fs = Self {
            view,
            cluster_size: bps * spc,
            heap_off: heap_offset * bps,
            fat,
            max_cluster: cluster_count as u32 + 1,
            root_cluster,
            label: None,
        };
        fs.label = fs.read_label();
        Ok(fs)
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    fn read_label(&self) -> Option<String> {
        let data = self.read_chain(self.root_cluster, false, 1024 * 1024).ok()?;
        let mut i = 0usize;
        let n = data.len() / 32;
        while i < n {
            let e = &data[i * 32..i * 32 + 32];
            let t = e[0] & 0x7F;
            if e[0] == 0 {
                break;
            }
            if t == 0x03 {
                // Volume label entry: char count at byte 1, UTF-16 at byte 2.
                let count = (e[1] as usize).min(11);
                let s = utf16(&e[2..2 + count * 2]);
                let t = s.trim().to_string();
                if !t.is_empty() {
                    return Some(t);
                }
            }
            i += 1;
        }
        None
    }

    fn next_cluster(&self, c: u32) -> u32 {
        let v = self.fat.get(c as usize).copied().unwrap_or(0);
        if v >= 0xFFFF_FFF8 {
            0
        } else {
            v
        }
    }

    fn cluster_offset(&self, c: u32) -> Result<u64> {
        if c < 2 || c > self.max_cluster {
            bail!("exfat: cluster {c} is out of range");
        }
        Ok(self.heap_off + (c as u64 - 2) * self.cluster_size)
    }

    fn read_chain(&self, start: u32, no_fat_chain: bool, max_bytes: usize) -> Result<Vec<u8>> {
        if start < 2 || max_bytes == 0 {
            return Ok(Vec::new());
        }
        if no_fat_chain {
            let avail = (self.max_cluster as u64 - start as u64 + 1) * self.cluster_size;
            let n = avail.min(max_bytes as u64) as usize;
            let mut buf = vec![0u8; n];
            let off = self.cluster_offset(start)?;
            let got = self.view.read_at(off, &mut buf)?;
            buf.truncate(got);
            return Ok(buf);
        }
        let mut out = Vec::new();
        let mut c = start;
        let mut seen: HashSet<u32> = HashSet::new();
        while c >= 2 && c <= self.max_cluster && out.len() < max_bytes {
            if !seen.insert(c) {
                break;
            }
            let off = self.cluster_offset(c)?;
            let n = self.cluster_size.min((max_bytes - out.len()) as u64) as usize;
            let mut buf = vec![0u8; n];
            self.view.read_exact(off, &mut buf)?;
            out.extend_from_slice(&buf);
            let next = self.next_cluster(c);
            if next < 2 || next == c {
                break;
            }
            c = next;
        }
        Ok(out)
    }

    fn parse_dir(&self, data: &[u8], out: &mut Vec<RawEntry>) {
        let mut i = 0usize;
        let n_entries = data.len() / 32;
        while i < n_entries {
            let e = &data[i * 32..i * 32 + 32];
            let etype = e[0];
            if etype == 0x00 {
                break;
            }
            let base = etype & 0x7F;
            if base == 0x05 {
                // File entry: 0x85 in use, 0x05 deleted.
                let in_use = etype & 0x80 != 0;
                let sec_count = e[1] as usize;
                let attrs = le16(e, 4);
                let crtime = exfat_time(le32(e, 8));
                let mtime = exfat_time(le32(e, 12));
                let atime = exfat_time(le32(e, 16));
                let mut name_units: Vec<u16> = Vec::new();
                let mut stream: Option<(bool, u32, u64)> = None;
                let last = (i + 1 + sec_count).min(n_entries);
                let mut j = i + 1;
                while j < last {
                    let se = &data[j * 32..j * 32 + 32];
                    match se[0] & 0x7F {
                        0x40 => {
                            let flags = se[1];
                            let no_fat = flags & 0x02 != 0;
                            let first = le32(se, 20);
                            let data_len = le64(se, 24);
                            stream = Some((no_fat, first, data_len));
                        }
                        0x41 => {
                            for c in se[2..32].chunks_exact(2) {
                                let u = u16::from_le_bytes([c[0], c[1]]);
                                if u == 0 || u == 0xFFFF {
                                    break;
                                }
                                name_units.push(u);
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let name = String::from_utf16_lossy(&name_units);
                let (no_fat, first, data_len) = stream.unwrap_or((false, 0, 0));
                if !name.is_empty() && name != "." && name != ".." {
                    out.push(RawEntry {
                        name: name.replace('/', "_"),
                        first_cluster: first,
                        no_fat_chain: no_fat,
                        size: data_len,
                        is_dir: attrs & 0x10 != 0,
                        deleted: !in_use,
                        atime,
                        mtime,
                        ctime: crtime,
                    });
                }
                i = last;
                continue;
            }
            i += 1;
        }
    }

    pub fn walk(&self) -> Result<Vec<ExfatEntry>> {
        let mut out = Vec::new();
        out.push(ExfatEntry {
            inode: encode_inode(self.root_cluster, false),
            parent_path: String::new(),
            path: "/".into(),
            name: "/".into(),
            kind: KIND_DIR,
            size: 0,
            mode: 0o755,
            atime: 0,
            mtime: 0,
            ctime: 0,
            deleted: false,
        });
        let mut queue: Vec<(u32, String)> = vec![(self.root_cluster, "/".to_string())];
        let mut visited: HashSet<u32> = HashSet::new();
        visited.insert(self.root_cluster);
        while let Some((dir_cluster, dir_path)) = queue.pop() {
            let data = match self.read_chain(dir_cluster, false, 64 * 1024 * 1024) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let mut entries = Vec::new();
            self.parse_dir(&data, &mut entries);
            for e in entries {
                let path = if dir_path == "/" {
                    format!("/{}", e.name)
                } else {
                    format!("{}/{}", dir_path, e.name)
                };
                let kind = if e.is_dir { KIND_DIR } else { KIND_FILE };
                out.push(ExfatEntry {
                    inode: encode_inode(e.first_cluster, e.no_fat_chain),
                    parent_path: dir_path.clone(),
                    path: path.clone(),
                    name: e.name.clone(),
                    kind,
                    size: if kind == KIND_FILE { e.size as i64 } else { 0 },
                    mode: if kind == KIND_DIR { 0o755 } else { 0o644 },
                    atime: e.atime,
                    mtime: e.mtime,
                    ctime: e.ctime,
                    deleted: e.deleted,
                });
                if e.is_dir
                    && !e.deleted
                    && e.first_cluster >= 2
                    && visited.insert(e.first_cluster)
                {
                    queue.push((e.first_cluster, path));
                }
            }
        }
        out.sort_by(|a, b| {
            if a.path == "/" {
                std::cmp::Ordering::Less
            } else if b.path == "/" {
                std::cmp::Ordering::Greater
            } else {
                a.path.cmp(&b.path)
            }
        });
        out.dedup_by(|a, b| a.path == b.path);
        Ok(out)
    }

    pub fn read_file(&self, ino: i64, size: u64, max: usize) -> Result<Vec<u8>> {
        let (cluster, no_fat) = decode_inode(ino);
        if cluster < 2 || size == 0 {
            return Ok(Vec::new());
        }
        let want = (size as usize).min(max);
        let mut data = self.read_chain(cluster, no_fat, want)?;
        data.truncate(want);
        Ok(data)
    }

    pub fn read_many(&self, items: &[(i64, i64)], max: usize) -> HashMap<i64, Vec<u8>> {
        let mut out = HashMap::new();
        for &(ino, size) in items {
            if size <= 0 {
                continue;
            }
            if let Ok(data) = self.read_file(ino, size as u64, max) {
                out.insert(ino, data);
            }
        }
        out
    }
}

struct RawEntry {
    name: String,
    first_cluster: u32,
    no_fat_chain: bool,
    size: u64,
    is_dir: bool,
    deleted: bool,
    atime: i64,
    mtime: i64,
    ctime: i64,
}

pub fn index_exfat(db: &mut Db, volume_id: i64, view: View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let fs = Exfat::open(view)?;
    let entries = fs.walk()?;
    let mut stats = IndexStats::default();
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,0,?9,?10,?11,0,?12)",
        )?;
        let mut db_err: Option<anyhow::Error> = None;
        for e in &entries {
            stats.entries += 1;
            match e.kind {
                KIND_DIR => stats.dirs += 1,
                KIND_FILE => stats.files += 1,
                _ => {}
            }
            if e.deleted {
                stats.deleted += 1;
            }
            if let Err(err) = stmt.execute(rusqlite::params![
                volume_id,
                e.inode,
                e.parent_path,
                e.path,
                e.name,
                e.kind,
                e.size,
                e.mode,
                e.atime,
                e.mtime,
                e.ctime,
                e.deleted as i64
            ]) {
                db_err = Some(err.into());
                break;
            }
        }
        if let Some(err) = db_err {
            return Err(err);
        }
    }
    tx.commit()?;
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}
