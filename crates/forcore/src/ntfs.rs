//! Native NTFS reader: MFT, attributes, data runs, ADS, and deleted records.
//!
//! Reads directly from a `View` (partition / VDI / VMDK / LUKS / qcow2), so
//! NTFS inside containers needs no raw cache and no Sleuth Kit process.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::db::{Db, KIND_DIR, KIND_FILE, KIND_LINK};
use crate::index::IndexStats;
use crate::view::View;

const ATTR_STANDARD: u32 = 0x10;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_VOLUME_NAME: u32 = 0x60;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;

#[derive(Clone, Debug)]
struct Run {
    lcn: u64,
    len: u64,
    sparse: bool,
}

#[derive(Clone, Debug)]
struct DataAttr {
    name: String,
    resident: Option<Vec<u8>>,
    runs: Vec<Run>,
    real_size: u64,
    compressed: bool,
}

#[derive(Debug, Clone)]
pub struct NtfsEntry {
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
    pub crtime: i64,
    pub deleted: bool,
}

#[derive(Clone, Debug)]
struct FileName {
    parent: u64,
    namespace: u8,
    name: String,
    real_size: u64,
    reparse: bool,
    crtime: i64,
    mtime: i64,
    ctime: i64,
    atime: i64,
}

struct Record {
    in_use: bool,
    is_dir: bool,
    has_name: bool,
    parent: u64,
    name: String,
    real_size: u64,
    reparse: bool,
    data: Vec<DataAttr>,
    crtime: i64,
    mtime: i64,
    ctime: i64,
    atime: i64,
}

struct MftStream {
    runs: Vec<Run>,
    total: u64,
}

pub struct Ntfs<'a> {
    view: View<'a>,
    cluster_size: u64,
    record_size: u64,
    mft: MftStream,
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

/// Windows FILETIME (100 ns since 1601-01-01) -> unix seconds.
fn filetime(raw: u64) -> i64 {
    if raw == 0 {
        return 0;
    }
    let secs = (raw / 10_000_000) as i64;
    let unix = secs - 11_644_473_600;
    if unix > 0 {
        unix
    } else {
        0
    }
}

fn decode_runs(data: &[u8]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut lcn: i64 = 0;
    while pos < data.len() {
        let head = data[pos];
        if head == 0 {
            break;
        }
        let len_size = (head & 0x0F) as usize;
        let off_size = (head >> 4) as usize;
        pos += 1;
        if len_size == 0 || len_size > 8 || off_size > 8 || pos + len_size + off_size > data.len()
        {
            break;
        }
        let mut len = 0u64;
        for i in 0..len_size {
            len |= (data[pos + i] as u64) << (8 * i);
        }
        let mut delta: i64 = 0;
        if off_size > 0 {
            for i in 0..off_size {
                delta |= (data[pos + len_size + i] as i64) << (8 * i);
            }
            // Sign-extend the offset field.
            let bits = off_size * 8;
            if bits < 64 && (delta & (1 << (bits - 1))) != 0 {
                delta |= !0i64 << bits;
            }
        }
        pos += len_size + off_size;
        if len == 0 {
            break;
        }
        if off_size == 0 {
            out.push(Run {
                lcn: 0,
                len,
                sparse: true,
            });
        } else {
            lcn += delta;
            if lcn < 0 {
                break;
            }
            out.push(Run {
                lcn: lcn as u64,
                len,
                sparse: false,
            });
        }
    }
    out
}

fn runs_total_bytes(runs: &[Run], cluster_size: u64) -> u64 {
    runs.iter().map(|r| r.len).sum::<u64>() * cluster_size
}

struct Parsed {
    names: Vec<FileName>,
    data: Vec<DataAttr>,
    si_times: Option<(i64, i64, i64, i64)>,
    volume_name: Option<String>,
}

fn parse_attr(raw: &[u8]) -> Option<DataAttr> {
    let non_res = raw[8] != 0;
    let name_len = raw[9] as usize;
    let name_off = le16(raw, 10) as usize;
    let mut name = String::new();
    if name_len > 0 && name_off + name_len * 2 <= raw.len() {
        name = utf16(&raw[name_off..name_off + name_len * 2]);
    }
    if non_res {
        let flags = le16(raw, 12);
        let run_off = le16(raw, 32) as usize;
        let real_size = le64(raw, 48);
        let compressed = flags & 0x0001 != 0 || flags & 0x4000 != 0;
        let runs = if run_off < raw.len() {
            decode_runs(&raw[run_off..])
        } else {
            Vec::new()
        };
        Some(DataAttr {
            name,
            resident: None,
            runs,
            real_size,
            compressed,
        })
    } else {
        let value_len = le32(raw, 16) as usize;
        let value_off = le16(raw, 20) as usize;
        if value_off > raw.len() || value_off + value_len > raw.len() {
            return None;
        }
        let val = raw[value_off..value_off + value_len].to_vec();
        Some(DataAttr {
            name,
            real_size: value_len as u64,
            resident: Some(val),
            runs: Vec::new(),
            compressed: false,
        })
    }
}

fn parse_record_attrs(raw: &[u8]) -> Parsed {
    let mut out = Parsed {
        names: Vec::new(),
        data: Vec::new(),
        si_times: None,
        volume_name: None,
    };
    if raw.len() < 48 || &raw[..4] != b"FILE" {
        return out;
    }
    let attr_off = le16(raw, 20) as usize;
    let mut pos = attr_off;
    while pos + 16 <= raw.len() {
        let type_id = le32(raw, pos);
        if type_id == ATTR_END {
            break;
        }
        let len = le32(raw, pos + 4) as usize;
        if len < 16 || pos + len > raw.len() {
            break;
        }
        let body = &raw[pos..pos + len];
        let non_res = body[8] != 0;
        match type_id {
            ATTR_STANDARD if !non_res => {
                if let Some(v) = parse_attr(body) {
                    if let Some(val) = &v.resident {
                        if val.len() >= 32 {
                            out.si_times = Some((
                                filetime(le64(val, 0)),
                                filetime(le64(val, 8)),
                                filetime(le64(val, 16)),
                                filetime(le64(val, 24)),
                            ));
                        }
                    }
                }
            }
            ATTR_FILE_NAME if !non_res => {
                let value_len = le32(body, 16) as usize;
                let value_off = le16(body, 20) as usize;
                if value_off + value_len <= body.len() && value_len >= 66 {
                    let val = &body[value_off..value_off + value_len];
                    let parent = le64(val, 0) & 0x0000_FFFF_FFFF_FFFF;
                    let nlen = val[64] as usize;
                    let ns = val[65];
                    if 66 + nlen * 2 <= val.len() {
                        let name = utf16(&val[66..66 + nlen * 2]);
                        out.names.push(FileName {
                            parent,
                            namespace: ns,
                            name,
                            real_size: le64(val, 48),
                            reparse: le32(val, 56) & 0x400 != 0,
                            crtime: filetime(le64(val, 8)),
                            mtime: filetime(le64(val, 16)),
                            ctime: filetime(le64(val, 24)),
                            atime: filetime(le64(val, 32)),
                        });
                    }
                }
            }
            ATTR_VOLUME_NAME if !non_res => {
                if let Some(v) = parse_attr(body) {
                    if let Some(val) = &v.resident {
                        let s = utf16(val);
                        if !s.trim().is_empty() {
                            out.volume_name = Some(s.trim().to_string());
                        }
                    }
                }
            }
            ATTR_DATA => {
                if let Some(d) = parse_attr(body) {
                    out.data.push(d);
                }
            }
            _ => {}
        }
        pos += len;
    }
    out
}

fn pick_name(names: &[FileName]) -> Option<&FileName> {
    // Prefer Win32 & DOS, then Win32, then POSIX, then DOS 8.3.
    fn rank(ns: u8) -> u8 {
        match ns {
            3 => 0,
            1 => 1,
            0 => 2,
            _ => 3,
        }
    }
    names
        .iter()
        .filter(|n| !n.name.is_empty() && n.name != "." && n.name != "$I30")
        .min_by_key(|n| rank(n.namespace))
}

impl<'a> Ntfs<'a> {
    pub fn open(view: View<'a>) -> Result<Self> {
        let mut boot = [0u8; 512];
        view.read_exact(0, &mut boot).context("ntfs: failed to read boot sector")?;
        if &boot[3..11] != b"NTFS    " {
            bail!("ntfs: bad OEM signature");
        }
        let bps = le16(&boot, 11) as u64;
        let spc = boot[13] as u64;
        if bps < 512 || bps > 4096 || bps % 512 != 0 || spc == 0 || spc > 128 || !spc.is_power_of_two() {
            bail!("ntfs: invalid sector/cluster geometry");
        }
        let cluster_size = bps * spc;
        let mft_lcn = le64(&boot, 0x30);
        let cpm = boot[0x40] as i8;
        let record_size = if cpm > 0 {
            cpm as u64 * cluster_size
        } else if cpm < 0 {
            1u64 << (-(cpm as i32) as u32)
        } else {
            bail!("ntfs: invalid MFT record size")
        };
        if record_size < 512 || record_size > 65536 || !record_size.is_power_of_two() {
            bail!("ntfs: unsupported MFT record size {record_size}");
        }

        // Record 0 describes the $MFT data stream (where all records live).
        let mft_off = mft_lcn
            .checked_mul(cluster_size)
            .context("ntfs: MFT offset overflow")?;
        let mut rec0 = vec![0u8; record_size as usize];
        view.read_exact(mft_off, &mut rec0)
            .context("ntfs: failed to read $MFT record")?;
        apply_fixup(&mut rec0);
        let parsed0 = parse_record_attrs(&rec0);
        let mft_data = parsed0
            .data
            .iter()
            .find(|d| d.name.is_empty())
            .context("ntfs: $MFT has no unnamed $DATA attribute")?;
        let runs = if let Some(res) = &mft_data.resident {
            // Extremely small test volumes may keep $MFT resident.
            let mut s = Self {
                view: view.clone(),
                cluster_size,
                record_size,
                mft: MftStream {
                    runs: Vec::new(),
                    total: 0,
                },
                label: None,
            };
            s.label = s.read_label().ok().flatten();
            // Fall back to direct reads at mft_off for resident MFT.
            let total = res.len() as u64;
            s.mft = MftStream {
                runs: vec![Run {
                    lcn: mft_off / cluster_size,
                    len: total.div_ceil(cluster_size),
                    sparse: false,
                }],
                total,
            };
            return Ok(s);
        } else {
            mft_data.runs.clone()
        };
        let total = if mft_data.real_size > 0 {
            mft_data.real_size
        } else {
            runs_total_bytes(&runs, cluster_size)
        };
        if total < record_size {
            bail!("ntfs: $MFT stream is too small");
        }
        let mut ntfs = Self {
            view,
            cluster_size,
            record_size,
            mft: MftStream { runs, total },
            label: None,
        };
        ntfs.label = ntfs.read_label().ok().flatten();
        Ok(ntfs)
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    fn read_mft_record(&self, rec_no: u64) -> Result<Option<Vec<u8>>> {
        let off = rec_no
            .checked_mul(self.record_size)
            .context("ntfs: record offset overflow")?;
        if off + self.record_size > self.mft.total {
            return Ok(None);
        }
        let mut buf = vec![0u8; self.record_size as usize];
        self.read_stream(&self.mft.runs, off, &mut buf)?;
        apply_fixup(&mut buf);
        Ok(Some(buf))
    }

    fn read_stream(&self, runs: &[Run], off: u64, buf: &mut [u8]) -> Result<()> {
        let mut done = 0usize;
        let mut want_off = off;
        let mut run_start = 0u64;
        for r in runs {
            let run_bytes = r.len.saturating_mul(self.cluster_size);
            if done >= buf.len() {
                break;
            }
            if want_off >= run_start + run_bytes {
                run_start += run_bytes;
                continue;
            }
            let skip = want_off.saturating_sub(run_start);
            let avail = run_bytes - skip;
            let n = avail.min((buf.len() - done) as u64) as usize;
            if r.sparse {
                buf[done..done + n].fill(0);
            } else {
                let pos = r
                    .lcn
                    .checked_mul(self.cluster_size)
                    .and_then(|b| b.checked_add(skip))
                    .context("ntfs: run offset overflow")?;
                self.view
                    .read_exact(pos, &mut buf[done..done + n])
                    .context("ntfs: failed to read stream")?;
            }
            done += n;
            want_off += n as u64;
            run_start += run_bytes;
        }
        if done < buf.len() {
            buf[done..].fill(0);
        }
        Ok(())
    }

    fn read_label(&self) -> Result<Option<String>> {
        let Some(raw) = self.read_mft_record(3)? else {
            return Ok(None);
        };
        let p = parse_record_attrs(&raw);
        Ok(p.volume_name)
    }

    fn parse_record(&self, rec_no: u64, raw: &[u8]) -> Option<Record> {
        if raw.len() < 48 || &raw[..4] != b"FILE" {
            return None;
        }
        let flags = le16(raw, 22);
        let in_use = flags & 1 != 0;
        let is_dir = flags & 2 != 0;
        let parsed = parse_record_attrs(raw);
        if parsed.names.is_empty() && rec_no != 5 {
            return None;
        }
        let chosen = if rec_no == 5 {
            None
        } else {
            pick_name(&parsed.names)
        };
        let (parent, name, fn_size, fn_reparse, fn_times) = match chosen {
            Some(f) => (
                f.parent,
                f.name.clone(),
                f.real_size,
                f.reparse,
                (f.crtime, f.mtime, f.ctime, f.atime),
            ),
            None => (5, ".".to_string(), 0, false, (0, 0, 0, 0)),
        };
        let (crtime, mtime, ctime, atime) = parsed.si_times.unwrap_or(fn_times);
        let unnamed_size = parsed
            .data
            .iter()
            .find(|d| d.name.is_empty())
            .map(|d| d.real_size)
            .unwrap_or(0);
        let real_size = if unnamed_size > 0 { unnamed_size } else { fn_size };
        Some(Record {
            in_use,
            is_dir,
            has_name: rec_no == 5 || chosen.is_some(),
            parent,
            name,
            real_size,
            reparse: fn_reparse,
            data: parsed.data,
            crtime,
            mtime,
            ctime,
            atime,
        })
    }

    /// Read the whole MFT once and resolve paths for every visible record.
    pub fn walk(&self) -> Result<Vec<NtfsEntry>> {
        let total_records = self.mft.total / self.record_size;
        let mut recs: HashMap<u64, Record> = HashMap::new();
        for i in 0..total_records {
            let Some(mut raw) = self.read_mft_record(i)? else {
                continue;
            };
            // Fixup already applied by read_mft_record.
            let _ = &mut raw;
            if let Some(r) = self.parse_record(i, &raw) {
                recs.insert(i, r);
            }
        }
        let root_times = recs
            .get(&5)
            .map(|r| (r.atime, r.mtime, r.ctime, r.crtime))
            .unwrap_or((0, 0, 0, 0));
        let mut out = Vec::new();
        out.push(NtfsEntry {
            inode: 5,
            parent_path: String::new(),
            path: "/".into(),
            name: "/".into(),
            kind: KIND_DIR,
            size: 0,
            mode: 0o755,
            atime: root_times.0,
            mtime: root_times.1,
            ctime: root_times.2,
            crtime: root_times.3,
            deleted: false,
        });

        let mut resolved: Vec<NtfsEntry> = Vec::new();
        for (&rec_no, rec) in &recs {
            if rec_no < 16 || !rec.has_name || rec.name == "." || rec.name == ".." {
                continue;
            }
            // Skip system records below $Extend (record 11) or other metadata.
            let mut parts: Vec<String> = Vec::new();
            let mut cur = rec.parent;
            let mut ok = true;
            let mut seen: HashSet<u64> = HashSet::new();
            let mut depth = 0;
            while cur != 5 {
                if depth > 96 || !seen.insert(cur) || cur == rec_no {
                    ok = false;
                    break;
                }
                depth += 1;
                let Some(pr) = recs.get(&cur) else {
                    ok = false;
                    break;
                };
                if cur < 16 {
                    ok = false;
                    break;
                }
                if !pr.name.is_empty() && pr.name != "." && pr.name != ".." {
                    parts.push(pr.name.clone());
                }
                if pr.parent == cur {
                    ok = false;
                    break;
                }
                cur = pr.parent;
            }
            if !ok {
                // Orphan or deleted parent: attach to root so it stays visible.
                parts.clear();
                cur = 5;
            }
            let _ = cur;
            parts.reverse();
            let safe_name = rec.name.replace('/', "_");
            let mut path = String::new();
            for p in &parts {
                path.push('/');
                path.push_str(&p.replace('/', "_"));
            }
            let parent_path = if path.is_empty() { "/".to_string() } else { path.clone() };
            path.push('/');
            path.push_str(&safe_name);
            let kind = if rec.is_dir {
                KIND_DIR
            } else if rec.reparse {
                KIND_LINK
            } else {
                KIND_FILE
            };
            let size = if kind == KIND_DIR { 0 } else { rec.real_size as i64 };
            let mode = if kind == KIND_DIR { 0o755 } else { 0o644 };
            let entry = NtfsEntry {
                inode: rec_no as i64,
                parent_path: parent_path.clone(),
                path: path.clone(),
                name: safe_name.clone(),
                kind,
                size,
                mode,
                atime: rec.atime,
                mtime: rec.mtime,
                ctime: rec.ctime,
                crtime: rec.crtime,
                deleted: !rec.in_use,
            };
            resolved.push(entry);

            // Named $DATA attributes (Alternate Data Streams) become extra
            // file nodes with path "file:stream" and a negative inode key.
            if kind != KIND_DIR {
                let mut named_idx = 0usize;
                for d in rec.data.iter() {
                    if d.name.is_empty() {
                        continue;
                    }
                    let ino = ads_inode(rec_no, named_idx);
                    named_idx += 1;
                    let stream = d.name.replace('/', "_");
                    let ads_path = format!("{path}:{stream}");
                    let ads_name = format!("{safe_name}:{stream}");
                    resolved.push(NtfsEntry {
                        inode: ino,
                        parent_path: parent_path.clone(),
                        path: ads_path,
                        name: ads_name,
                        kind: KIND_FILE,
                        size: d.real_size as i64,
                        mode: 0o644,
                        atime: rec.atime,
                        mtime: rec.mtime,
                        ctime: rec.ctime,
                        crtime: rec.crtime,
                        deleted: !rec.in_use,
                    });
                }
            }
        }

        // Deduplicate paths: keep in-use entries over deleted ones.
        let mut best: HashMap<String, NtfsEntry> = HashMap::new();
        for e in resolved {
            match best.get(&e.path) {
                Some(prev) if !prev.deleted && e.deleted => {}
                Some(prev) if prev.deleted == e.deleted && prev.inode <= e.inode => {}
                _ => {
                    best.insert(e.path.clone(), e);
                }
            }
        }
        let mut list: Vec<NtfsEntry> = best.into_values().collect();
        list.sort_by(|a, b| a.path.cmp(&b.path));
        out.extend(list);
        Ok(out)
    }

    /// Read up to `max` bytes of a file (or named ADS) by encoded inode.
    pub fn read_file(&self, ino: i64, max: usize) -> Result<Vec<u8>> {
        let (rec_no, ads_idx) = decode_inode(ino);
        let Some(raw) = self.read_mft_record(rec_no)? else {
            bail!("ntfs: record {rec_no} not found");
        };
        let rec = self
            .parse_record(rec_no, &raw)
            .with_context(|| format!("ntfs: record {rec_no} is not a file record"))?;
        let attr = match ads_idx {
            None => rec.data.iter().find(|d| d.name.is_empty()),
            Some(i) => rec.data.iter().filter(|d| !d.name.is_empty()).nth(i),
        };
        let Some(attr) = attr else {
            return Ok(Vec::new());
        };
        if attr.compressed {
            bail!("ntfs: compressed/encrypted $DATA is not supported yet");
        }
        let want = (attr.real_size as usize).min(max);
        if let Some(res) = &attr.resident {
            return Ok(res[..res.len().min(want)].to_vec());
        }
        let mut out = vec![0u8; want];
        self.read_runs_upto(&attr.runs, &mut out)?;
        Ok(out)
    }

    fn read_runs_upto(&self, runs: &[Run], out: &mut [u8]) -> Result<()> {
        let mut done = 0usize;
        for r in runs {
            if done >= out.len() {
                break;
            }
            let run_bytes = r.len.saturating_mul(self.cluster_size);
            let n = (run_bytes as usize).min(out.len() - done);
            if r.sparse {
                out[done..done + n].fill(0);
            } else {
                let pos = r.lcn * self.cluster_size;
                self.view
                    .read_exact(pos, &mut out[done..done + n])
                    .context("ntfs: failed to read file data")?;
            }
            done += n;
        }
        Ok(())
    }

    /// Read several files in one pass (one MFT scan is not repeated per file).
    pub fn read_many(&self, inos: &HashSet<i64>, max: usize) -> Result<HashMap<i64, Vec<u8>>> {
        let mut out = HashMap::new();
        for &ino in inos {
            if let Ok(data) = self.read_file(ino, max) {
                out.insert(ino, data);
            }
        }
        Ok(out)
    }
}

fn ads_inode(rec_no: u64, idx: usize) -> i64 {
    -(((rec_no as i64) << 10) | (idx as i64)) - 1
}

fn decode_inode(ino: i64) -> (u64, Option<usize>) {
    if ino >= 0 {
        (ino as u64, None)
    } else {
        let x = (-ino - 1) as u64;
        (x >> 10, Some((x & 0x3FF) as usize))
    }
}

/// Apply the NTFS update-sequence (fixup) array: restore the original last
/// two bytes of every sector from the USA and verify the USN.
fn apply_fixup(buf: &mut [u8]) {
    if buf.len() < 48 {
        return;
    }
    let usa_off = le16(buf, 4) as usize;
    let usa_cnt = le16(buf, 6) as usize;
    if usa_cnt < 2 || usa_off + usa_cnt * 2 > buf.len() {
        return;
    }
    let usn = [buf[usa_off], buf[usa_off + 1]];
    for i in 1..usa_cnt {
        let end = i * 512;
        if end > buf.len() {
            break;
        }
        // Only replace when the sector carries the expected USN; otherwise
        // the record is damaged and we leave it untouched.
        if buf[end - 2] == usn[0] && buf[end - 1] == usn[1] {
            buf[end - 2] = buf[usa_off + i * 2];
            buf[end - 1] = buf[usa_off + i * 2 + 1];
        }
    }
}

fn esc(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

pub fn index_ntfs(db: &mut Db, volume_id: i64, view: View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let fs = Ntfs::open(view)?;
    let entries = fs.walk()?;
    let mut stats = IndexStats::default();
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,0,?9,?10,?11,?12,?13)",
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
                e.crtime,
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
    let _ = esc("");
    Ok(stats)
}
