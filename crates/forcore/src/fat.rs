//! Native FAT12/16/32 reader: directory tree, LFN, deleted entries, file read.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::db::{Db, KIND_DIR, KIND_FILE};
use crate::index::IndexStats;
use crate::view::View;

#[derive(Debug, Clone)]
pub struct FatEntry {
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

enum FatKind {
    Fat12,
    Fat16,
    Fat32,
}

pub struct Fat<'a> {
    view: View<'a>,
    kind: FatKind,
    bps: u64,
    spc: u64,
    cluster_size: u64,
    fat: Vec<u32>,
    max_cluster: u32,
    root_cluster: u32,
    root_off: u64,
    root_entries: u64,
    data_start_sector: u64,
    label: Option<String>,
}

fn le16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn trim_label(b: &[u8]) -> Option<String> {
    let s: String = b
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as char)
        .collect();
    let t = s.trim().to_string();
    if t.is_empty() || t == "NO NAME" {
        None
    } else {
        Some(t)
    }
}

pub fn probe_label(boot: &[u8]) -> Option<String> {
    if boot.len() < 90 {
        return None;
    }
    let fat32 = &boot[82..87] == b"FAT32";
    if fat32 {
        trim_label(&boot[71..82])
    } else if &boot[54..57] == b"FAT" {
        trim_label(&boot[43..54])
    } else {
        None
    }
}

/// Convert an MS-DOS date/time pair to unix seconds (interpreted as UTC).
fn dos_time(date: u16, time: u16) -> i64 {
    if date == 0 {
        return 0;
    }
    let year = 1980 + ((date >> 9) & 0x7F) as i64;
    let month = ((date >> 5) & 0x0F) as i64;
    let day = (date & 0x1F) as i64;
    let hour = ((time >> 11) & 0x1F) as i64;
    let min = ((time >> 5) & 0x3F) as i64;
    let sec = ((time & 0x1F) * 2) as i64;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return 0;
    }
    // days_from_civil (Howard Hinnant)
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86400 + hour * 3600 + min * 60 + sec
}

impl<'a> Fat<'a> {
    pub fn open(view: View<'a>) -> Result<Self> {
        let mut boot = [0u8; 512];
        view.read_exact(0, &mut boot).context("fat: failed to read boot sector")?;
        let bps = le16(&boot, 11) as u64;
        let spc = boot[13] as u64;
        let reserved = le16(&boot, 14) as u64;
        let num_fats = boot[16] as u64;
        let root_entries = le16(&boot, 17) as u64;
        let total16 = le16(&boot, 19) as u64;
        let fat16 = le16(&boot, 22) as u64;
        let total32 = le32(&boot, 32) as u64;
        let fat32 = le32(&boot, 36) as u64;
        let total = if total16 != 0 { total16 } else { total32 };
        let fat_size = if fat16 != 0 { fat16 } else { fat32 };
        if bps < 512 || bps > 4096 || !bps.is_power_of_two() || spc == 0 || !spc.is_power_of_two() {
            bail!("fat: invalid sector/cluster geometry");
        }
        if reserved == 0 || num_fats == 0 || num_fats > 4 || fat_size == 0 || total == 0 {
            bail!("fat: invalid BPB fields");
        }
        let root_dir_sectors = (root_entries * 32 + bps - 1) / bps;
        let data_start_sector = reserved + num_fats * fat_size + root_dir_sectors;
        if data_start_sector >= total {
            bail!("fat: data area is outside the volume");
        }
        let data_sectors = total - data_start_sector;
        let clusters = data_sectors / spc;
        let kind = if clusters < 4085 {
            FatKind::Fat12
        } else if clusters < 65525 {
            FatKind::Fat16
        } else {
            FatKind::Fat32
        };
        // Read the first FAT (ignoring mirror copies).
        let fat_bytes = fat_size.checked_mul(bps).context("fat: FAT size overflow")?;
        if fat_bytes > 512 * 1024 * 1024 {
            bail!("fat: FAT is too large");
        }
        let mut raw = vec![0u8; fat_bytes as usize];
        view.read_exact(reserved * bps, &mut raw)
            .context("fat: failed to read FAT")?;
        let mut fat = Vec::new();
        match kind {
            FatKind::Fat12 => {
                let entries = ((clusters + 2) as usize).max(2);
                for c in 0..entries {
                    let off = c + c / 2;
                    if off + 1 >= raw.len() {
                        fat.push(0);
                        continue;
                    }
                    let v = u16::from_le_bytes([raw[off], raw[off + 1]]);
                    let val = if c & 1 == 0 { v & 0x0FFF } else { v >> 4 };
                    fat.push(val as u32);
                }
            }
            FatKind::Fat16 => {
                for c in raw.chunks_exact(2) {
                    fat.push(u16::from_le_bytes([c[0], c[1]]) as u32);
                }
            }
            FatKind::Fat32 => {
                for c in raw.chunks_exact(4) {
                    fat.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]) & 0x0FFF_FFFF);
                }
            }
        }
        let root_cluster = if matches!(kind, FatKind::Fat32) {
            le32(&boot, 44)
        } else {
            0
        };
        let root_off = (reserved + num_fats * fat_size) * bps;
        Ok(Self {
            view,
            kind,
            bps,
            spc,
            cluster_size: bps * spc,
            fat,
            max_cluster: clusters as u32 + 1,
            root_cluster,
            root_off,
            root_entries,
            data_start_sector,
            label: probe_label(&boot),
        })
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    fn next_cluster(&self, c: u32) -> u32 {
        let v = self.fat.get(c as usize).copied().unwrap_or(0);
        match self.kind {
            FatKind::Fat12 => {
                if v >= 0xFF8 {
                    0
                } else {
                    v
                }
            }
            FatKind::Fat16 => {
                if v >= 0xFFF8 {
                    0
                } else {
                    v
                }
            }
            FatKind::Fat32 => {
                if v >= 0x0FFF_FFF8 {
                    0
                } else {
                    v & 0x0FFF_FFFF
                }
            }
        }
    }

    fn cluster_offset(&self, c: u32) -> Result<u64> {
        if c < 2 || c > self.max_cluster {
            bail!("fat: cluster {c} is out of range");
        }
        let sector = self.data_start_sector + (c as u64 - 2) * self.spc;
        Ok(sector * self.bps)
    }

    fn read_chain(&self, start: u32, max_bytes: usize) -> Result<Vec<u8>> {
        if start < 2 {
            return Ok(Vec::new());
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

    fn read_chain_upto(&self, start: u32, max: usize) -> Result<Vec<u8>> {
        self.read_chain(start, max)
    }

    fn read_dir_bytes(&self, dir_cluster: u32) -> Result<Vec<u8>> {
        if matches!(self.kind, FatKind::Fat32) || dir_cluster != 0 {
            self.read_chain(dir_cluster, 64 * 1024 * 1024)
        } else {
            let mut buf = vec![0u8; (self.root_entries * 32) as usize];
            self.view.read_exact(self.root_off, &mut buf)?;
            Ok(buf)
        }
    }

    fn parse_dir(&self, data: &[u8]) -> Vec<DirEntry> {
        let mut out = Vec::new();
        let mut lfn_chunks: Vec<String> = Vec::new();
        let mut pos = 0usize;
        while pos + 32 <= data.len() {
            let e = &data[pos..pos + 32];
            pos += 32;
            let first = e[0];
            if first == 0x00 {
                break;
            }
            let attr = e[11];
            if attr == 0x0F {
                let mut chars = Vec::new();
                for &(a, b) in &[(1usize, 11usize), (14, 26), (28, 32)] {
                    for c in e[a..b].chunks_exact(2) {
                        chars.push(u16::from_le_bytes([c[0], c[1]]));
                    }
                }
                lfn_chunks.push(String::from_utf16_lossy(&chars));
                continue;
            }
            let deleted = first == 0xE5;
            if attr & 0x08 != 0 {
                // Volume label entry.
                lfn_chunks.clear();
                continue;
            }
            let name = if !lfn_chunks.is_empty() {
                let mut s = String::new();
                for chunk in lfn_chunks.iter().rev() {
                    s.push_str(chunk);
                }
                lfn_chunks.clear();
                let end = s.find('\u{0}').unwrap_or(s.len());
                s[..end].to_string()
            } else {
                let base = &e[0..8];
                let ext = &e[8..11];
                let base = if deleted {
                    let mut v = base.to_vec();
                    v[0] = b'_';
                    v
                } else if base[0] == 0x05 {
                    let mut v = base.to_vec();
                    v[0] = 0xE5;
                    v
                } else {
                    base.to_vec()
                };
                let mut b = String::from_utf8_lossy(&base).trim_end().to_string();
                let mut x = String::from_utf8_lossy(ext).trim_end().to_string();
                let ntres = e[12];
                if ntres & 0x08 != 0 {
                    b = b.to_lowercase();
                }
                if ntres & 0x10 != 0 {
                    x = x.to_lowercase();
                }
                if x.is_empty() {
                    b
                } else {
                    format!("{b}.{x}")
                }
            };
            if name.is_empty() || name == "." || name == ".." || name.chars().all(|c| c == '\u{ffff}') {
                continue;
            }
            let hi = if matches!(self.kind, FatKind::Fat32) {
                le16(e, 20) as u32
            } else {
                0
            };
            let start = (hi << 16) | le16(e, 26) as u32;
            let size = le32(e, 28) as u64;
            let is_dir = attr & 0x10 != 0;
            let cdate = le16(e, 16);
            let ctime = le16(e, 14);
            let mdate = le16(e, 24);
            let mtime = le16(e, 22);
            let adate = le16(e, 18);
            out.push(DirEntry {
                name: name.replace('/', "_"),
                start,
                size,
                is_dir,
                deleted,
                atime: dos_time(adate, 0),
                mtime: dos_time(mdate, mtime),
                ctime: dos_time(cdate, ctime),
            });
        }
        out
    }

    pub fn walk(&self) -> Result<Vec<FatEntry>> {
        let mut out = Vec::new();
        out.push(FatEntry {
            inode: 0,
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
        let root_cluster = if matches!(self.kind, FatKind::Fat32) {
            self.root_cluster
        } else {
            0
        };
        let mut queue: Vec<(u32, String)> = vec![(root_cluster, "/".to_string())];
        let mut visited: HashSet<u32> = HashSet::new();
        visited.insert(root_cluster);
        while let Some((dir_cluster, dir_path)) = queue.pop() {
            let data = match self.read_dir_bytes(dir_cluster) {
                Ok(d) => d,
                Err(_) => continue,
            };
            for e in self.parse_dir(&data) {
                let parent = dir_path.clone();
                let path = if parent == "/" {
                    format!("/{}", e.name)
                } else {
                    format!("{}/{}", parent, e.name)
                };
                let kind = if e.is_dir { KIND_DIR } else { KIND_FILE };
                let inode = if e.is_dir && matches!(self.kind, FatKind::Fat16 | FatKind::Fat12) {
                    0
                } else {
                    e.start as i64
                };
                out.push(FatEntry {
                    inode,
                    parent_path: parent.clone(),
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
                if e.is_dir && !e.deleted && e.start >= 2 && visited.insert(e.start) {
                    queue.push((e.start, path));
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
        if ino < 2 || size == 0 {
            return Ok(Vec::new());
        }
        let want = (size as usize).min(max);
        self.read_chain_upto(ino as u32, want)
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

struct DirEntry {
    name: String,
    start: u32,
    size: u64,
    is_dir: bool,
    deleted: bool,
    atime: i64,
    mtime: i64,
    ctime: i64,
}

pub fn index_fat(db: &mut Db, volume_id: i64, view: View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let fs = Fat::open(view)?;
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
