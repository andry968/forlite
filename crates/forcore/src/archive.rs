//! Archive listing and safe extraction (M7): zip, tar, gz/xz/zstd (single
//! member or compressed tar). Pure Rust, read-only, with anti-zip-bomb limits.

use std::io::{Read, Write};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 2000;
pub const MAX_EXTRACT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEntry {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub mtime: i64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy)]
enum Loc {
    Zip {
        local_off: usize,
        comp_size: usize,
        uncomp_size: u64,
        method: u16,
        flags: u16,
    },
    Stored {
        off: usize,
        len: usize,
    },
    Dir,
}

pub struct Archive {
    pub format: String,
    pub entries: Vec<ArchiveEntry>,
    locations: Vec<Loc>,
    data: Vec<u8>,
}

// ---------------- zip ----------------

pub struct ZipEntry {
    pub name: String,
    pub flags: u16,
    pub method: u16,
    pub mod_time: u16,
    pub mod_date: u16,
    pub comp_size: usize,
    pub uncomp_size: u64,
    pub local_off: usize,
    pub is_dir: bool,
}

pub fn is_zip(data: &[u8]) -> bool {
    data.len() >= 4 && &data[..4] == b"PK\x03\x04"
}

fn le16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn dos_time(date: u16, time: u16) -> i64 {
    let year = 1980 + ((date >> 9) & 0x7f) as i64;
    let month = ((date >> 5) & 0xf).max(1) as i64;
    let day = (date & 0x1f).max(1) as i64;
    let hour = ((time >> 11) & 0x1f) as i64;
    let min = ((time >> 5) & 0x3f) as i64;
    let sec = ((time & 0x1f) * 2) as i64;
    // Days since 1970-01-01 (Howard Hinnant civil-from-days inverse).
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86400 + hour * 3600 + min * 60 + sec
}

/// List the central directory of a ZIP archive.
pub fn list_zip(data: &[u8], max_entries: usize) -> Result<Vec<ZipEntry>> {
    if data.len() < 22 {
        bail!("not a ZIP archive");
    }
    let min = data.len().saturating_sub(22 + 65535);
    let mut eocd = None;
    let mut pos = data.len() - 22;
    loop {
        if le32(data, pos) == 0x0605_4b50 {
            let comment_len = le16(data, pos + 20) as usize;
            if pos + 22 + comment_len <= data.len() {
                eocd = Some(pos);
                break;
            }
        }
        if pos == min {
            break;
        }
        pos -= 1;
    }
    let Some(eocd) = eocd else {
        bail!("ZIP end-of-central-directory record not found");
    };
    let disk = le16(data, eocd + 4);
    let cd_disk = le16(data, eocd + 6);
    if disk != 0 || cd_disk != 0 {
        bail!("multi-disk ZIP archives are not supported");
    }
    let total = le16(data, eocd + 10) as usize;
    let cd_size = le32(data, eocd + 12) as usize;
    let cd_off = le32(data, eocd + 16) as usize;
    if total == 0xffff || cd_off == 0xffff_ffff || cd_size == 0xffff_ffff {
        bail!("ZIP64 archives are not supported yet");
    }
    if cd_off.checked_add(cd_size).map(|e| e > data.len()).unwrap_or(true) {
        bail!("corrupt ZIP central directory");
    }
    if total > max_entries {
        bail!("archive has too many entries (limit {max_entries})");
    }
    let mut entries = Vec::with_capacity(total.min(1024));
    let mut p = cd_off;
    for _ in 0..total {
        if p + 46 > data.len() || le32(data, p) != 0x0201_4b50 {
            bail!("corrupt ZIP central directory entry");
        }
        let flags = le16(data, p + 8);
        let method = le16(data, p + 10);
        let mod_time = le16(data, p + 12);
        let mod_date = le16(data, p + 14);
        let comp_size = le32(data, p + 20) as usize;
        let uncomp_size = le32(data, p + 24) as u64;
        let name_len = le16(data, p + 28) as usize;
        let extra_len = le16(data, p + 30) as usize;
        let comment_len = le16(data, p + 32) as usize;
        let local_off = le32(data, p + 42) as usize;
        if p + 46 + name_len > data.len() {
            bail!("corrupt ZIP entry name");
        }
        let name = String::from_utf8_lossy(&data[p + 46..p + 46 + name_len]).to_string();
        let is_dir = name.ends_with('/');
        entries.push(ZipEntry {
            name,
            flags,
            method,
            mod_time,
            mod_date,
            comp_size,
            uncomp_size,
            local_off,
            is_dir,
        });
        p += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// Extract one ZIP entry with a hard output size limit.
pub fn extract_zip_entry(data: &[u8], e: &ZipEntry, max: usize) -> Result<Vec<u8>> {
    if e.flags & 1 != 0 {
        bail!("encrypted ZIP entries are not supported");
    }
    if e.is_dir {
        return Ok(Vec::new());
    }
    let lo = e.local_off;
    if lo + 30 > data.len() || le32(data, lo) != 0x0403_4b50 {
        bail!("corrupt ZIP local header");
    }
    if e.uncomp_size > max as u64 {
        bail!("entry is too large to extract ({})", e.uncomp_size);
    }
    let name_len = le16(data, lo + 26) as usize;
    let extra_len = le16(data, lo + 28) as usize;
    let start = lo + 30 + name_len + extra_len;
    if start + e.comp_size > data.len() {
        bail!("corrupt ZIP entry data");
    }
    let comp = &data[start..start + e.comp_size];
    match e.method {
        0 => {
            if comp.len() > max {
                bail!("entry exceeds extraction limit");
            }
            Ok(comp.to_vec())
        }
        8 => {
            let mut d = flate2::read::DeflateDecoder::new(comp);
            let mut out = Vec::new();
            let mut buf = [0u8; 32 * 1024];
            loop {
                let n = d.read(&mut buf).context("ZIP deflate decode failed")?;
                if n == 0 {
                    break;
                }
                if out.len() + n > max {
                    bail!("entry exceeds extraction limit ({max} bytes)");
                }
                out.extend_from_slice(&buf[..n]);
            }
            Ok(out)
        }
        m => bail!("unsupported ZIP compression method {m}"),
    }
}

/// Read a member by name from an in-memory ZIP (used for OOXML parsing).
pub fn zip_read_by_name(data: &[u8], name: &str, max: usize) -> Result<Option<Vec<u8>>> {
    let entries = list_zip(data, MAX_ENTRIES)?;
    let Some(e) = entries.iter().find(|e| e.name == name) else {
        return Ok(None);
    };
    Ok(Some(extract_zip_entry(data, e, max)?))
}

// ---------------- tar ----------------

fn octal(b: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(b).ok()?;
    let t = s.trim_matches(|c| c == '\0' || c == ' ');
    if t.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(t, 8).ok()
}

fn looks_tar(data: &[u8]) -> bool {
    data.len() >= 512 && (&data[257..262] == b"ustar" || data[257] == 0 && data.len() >= 512)
}

fn parse_tar(data: Vec<u8>, format: &str) -> Result<Archive> {
    let mut entries = Vec::new();
    let mut locs = Vec::new();
    let n = data.len();
    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    while pos + 512 <= n {
        let block = &data[pos..pos + 512];
        if block.iter().all(|&b| b == 0) {
            break;
        }
        let size = octal(&block[124..136]).unwrap_or(0) as usize;
        let mtime = octal(&block[136..148]).unwrap_or(0) as i64;
        let typeflag = block[156];
        let name_part = String::from_utf8_lossy(&block[0..100])
            .trim_matches('\0')
            .to_string();
        let prefix = String::from_utf8_lossy(&block[345..500])
            .trim_matches('\0')
            .to_string();
        let mut name = if prefix.is_empty() {
            name_part
        } else {
            format!("{prefix}/{name_part}")
        };
        if let Some(ln) = long_name.take() {
            name = ln;
        }
        let data_off = pos + 512;
        let data_end = data_off.saturating_add(size);
        if data_end > n {
            bail!("corrupt tar entry (data beyond end)");
        }
        match typeflag {
            b'L' => {
                // GNU long name: content of this entry is the next entry name.
                long_name = Some(
                    String::from_utf8_lossy(&data[data_off..data_end])
                        .trim_matches('\0')
                        .to_string(),
                );
            }
            b'5' | b'0' | 0 => {
                if entries.len() >= MAX_ENTRIES {
                    bail!("archive has too many entries (limit {MAX_ENTRIES})");
                }
                let is_dir = typeflag == b'5' || name.ends_with('/');
                entries.push(ArchiveEntry {
                    name: name.trim_end_matches('/').to_string(),
                    size: if is_dir { 0 } else { size as u64 },
                    compressed: if is_dir { 0 } else { size as u64 },
                    mtime,
                    is_dir,
                });
                locs.push(if is_dir {
                    Loc::Dir
                } else {
                    Loc::Stored {
                        off: data_off,
                        len: size,
                    }
                });
            }
            _ => {
                if entries.len() >= MAX_ENTRIES {
                    bail!("archive has too many entries (limit {MAX_ENTRIES})");
                }
                entries.push(ArchiveEntry {
                    name: name.trim_end_matches('/').to_string(),
                    size: size as u64,
                    compressed: size as u64,
                    mtime,
                    is_dir: false,
                });
                locs.push(Loc::Stored {
                    off: data_off,
                    len: size,
                });
            }
        }
        pos = data_off + ((size + 511) / 512) * 512;
    }
    Ok(Archive {
        format: format.to_string(),
        entries,
        locations: locs,
        data,
    })
}

// ---------------- compressed streams ----------------

struct LimitedVec {
    buf: Vec<u8>,
    max: usize,
}

impl Write for LimitedVec {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() + b.len() > self.max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "decompressed data exceeds limit",
            ));
        }
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn read_limited(r: &mut impl Read, max: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = r.read(&mut buf).context("decompression failed")?;
        if n == 0 {
            break;
        }
        if out.len() + n > max {
            bail!("decompressed data exceeds limit ({max} bytes)");
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn gzip_decompress(data: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut d = flate2::read::GzDecoder::new(data);
    read_limited(&mut d, max)
}

fn xz_decompress(data: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut cur = std::io::Cursor::new(data);
    let mut out = LimitedVec {
        buf: Vec::new(),
        max,
    };
    lzma_rs::xz_decompress(&mut cur, &mut out).map_err(|e| anyhow::anyhow!("xz decode failed: {e:?}"))?;
    Ok(out.buf)
}

fn zstd_decompress(data: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut d = zstd::stream::Decoder::new(data).context("zstd decoder failed")?;
    read_limited(&mut d, max)
}

fn strip_suffix(name: &str, suffixes: &[&str]) -> String {
    let lower = name.to_ascii_lowercase();
    for s in suffixes {
        if lower.ends_with(s) {
            return name[..name.len() - s.len()].to_string();
        }
    }
    name.to_string()
}

fn inner_archive(inner: Vec<u8>, name: &str, format: &str) -> Result<Archive> {
    if name.to_ascii_lowercase().ends_with(".tar") || looks_tar(&inner) {
        let mut a = parse_tar(inner, format)?;
        a.format = format.to_string();
        Ok(a)
    } else {
        let size = inner.len() as u64;
        Ok(Archive {
            format: format.to_string(),
            entries: vec![ArchiveEntry {
                name: name.to_string(),
                size,
                compressed: 0,
                mtime: 0,
                is_dir: false,
            }],
            locations: vec![Loc::Stored {
                off: 0,
                len: inner.len(),
            }],
            data: inner,
        })
    }
}

/// Detect the archive type from magic bytes, falling back to the extension.
pub fn detect_archive(name: &str, data: &[u8]) -> Option<&'static str> {
    let l = name.to_ascii_lowercase();
    // Compressed tar names must be checked before the compression magic,
    // otherwise a `.tar.gz` would be listed as a single gzip member.
    if l.ends_with(".tar.gz") || l.ends_with(".tgz") {
        return Some("tar.gz");
    }
    if l.ends_with(".tar.xz") || l.ends_with(".txz") {
        return Some("tar.xz");
    }
    if l.ends_with(".tar.zst") || l.ends_with(".tzst") {
        return Some("tar.zst");
    }
    if is_zip(data) {
        return Some("zip");
    }
    if data.len() >= 6 && &data[..6] == b"\xfd7zXZ\x00" {
        return Some("xz");
    }
    if data.len() >= 4 && &data[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        return Some("zstd");
    }
    if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
        return Some("gzip");
    }
    if data.len() >= 6 && &data[..6] == b"7z\xbc\xaf\x27\x1c" {
        return Some("7z");
    }
    if data.len() >= 4 && &data[..4] == b"Rar!" {
        return Some("rar");
    }
    if data.len() >= 512 && &data[257..262] == b"ustar" {
        return Some("tar");
    }
    if l.ends_with(".tar") {
        return Some("tar");
    }
    if l.ends_with(".gz") {
        return Some("gzip");
    }
    if l.ends_with(".xz") {
        return Some("xz");
    }
    if l.ends_with(".zst") {
        return Some("zstd");
    }
    if l.ends_with(".zip") {
        return Some("zip");
    }
    None
}

/// Open an archive from an in-memory file and list its entries.
pub fn open_archive(name: &str, data: &[u8]) -> Result<Archive> {
    if data.len() > MAX_ARCHIVE_BYTES {
        bail!(
            "archive is too large to view ({} bytes, limit {MAX_ARCHIVE_BYTES})",
            data.len()
        );
    }
    let Some(fmt) = detect_archive(name, data) else {
        bail!("unsupported archive format");
    };
    match fmt {
        "7z" => bail!("7z archives are not supported yet"),
        "rar" => bail!("RAR archives are not supported yet"),
        "zip" => {
            let zentries = list_zip(data, MAX_ENTRIES)?;
            let mut entries = Vec::with_capacity(zentries.len());
            let mut locs = Vec::with_capacity(zentries.len());
            for e in &zentries {
                entries.push(ArchiveEntry {
                    name: e.name.clone(),
                    size: if e.is_dir { 0 } else { e.uncomp_size },
                    compressed: if e.is_dir { 0 } else { e.comp_size as u64 },
                    mtime: dos_time(e.mod_date, e.mod_time),
                    is_dir: e.is_dir,
                });
                locs.push(if e.is_dir {
                    Loc::Dir
                } else {
                    Loc::Zip {
                        local_off: e.local_off,
                        comp_size: e.comp_size,
                        uncomp_size: e.uncomp_size,
                        method: e.method,
                        flags: e.flags,
                    }
                });
            }
            Ok(Archive {
                format: "zip".into(),
                entries,
                locations: locs,
                data: data.to_vec(),
            })
        }
        "tar" => parse_tar(data.to_vec(), "tar"),
        "gzip" => {
            let inner = gzip_decompress(data, MAX_ARCHIVE_BYTES)?;
            let inner_name = strip_suffix(name, &[".gz"]);
            let inner_name = if inner_name == name || inner_name.is_empty() {
                format!("{name}.out")
            } else {
                inner_name
            };
            inner_archive(inner, &inner_name, "gzip")
        }
        "tar.gz" => {
            let inner = gzip_decompress(data, MAX_ARCHIVE_BYTES)?;
            parse_tar(inner, "tar.gz")
        }
        "xz" => {
            let inner = xz_decompress(data, MAX_ARCHIVE_BYTES)?;
            let inner_name = strip_suffix(name, &[".xz"]);
            let inner_name = if inner_name == name || inner_name.is_empty() {
                format!("{name}.out")
            } else {
                inner_name
            };
            inner_archive(inner, &inner_name, "xz")
        }
        "tar.xz" => {
            let inner = xz_decompress(data, MAX_ARCHIVE_BYTES)?;
            parse_tar(inner, "tar.xz")
        }
        "zstd" => {
            let inner = zstd_decompress(data, MAX_ARCHIVE_BYTES)?;
            let inner_name = strip_suffix(name, &[".zst"]);
            let inner_name = if inner_name == name || inner_name.is_empty() {
                format!("{name}.out")
            } else {
                inner_name
            };
            inner_archive(inner, &inner_name, "zstd")
        }
        "tar.zst" => {
            let inner = zstd_decompress(data, MAX_ARCHIVE_BYTES)?;
            parse_tar(inner, "tar.zst")
        }
        other => bail!("unsupported archive format: {other}"),
    }
}

impl Archive {
    /// Extract entry `idx`, capped at `max` bytes.
    pub fn extract(&self, idx: usize, max: usize) -> Result<Vec<u8>> {
        let Some(loc) = self.locations.get(idx) else {
            bail!("archive entry not found");
        };
        match *loc {
            Loc::Dir => Ok(Vec::new()),
            Loc::Stored { off, len } => {
                if len > max {
                    bail!("entry is too large ({len} bytes)");
                }
                if off + len > self.data.len() {
                    bail!("corrupt archive entry");
                }
                Ok(self.data[off..off + len].to_vec())
            }
            Loc::Zip {
                local_off,
                comp_size,
                uncomp_size,
                method,
                flags,
            } => {
                let e = ZipEntry {
                    name: String::new(),
                    flags,
                    method,
                    mod_time: 0,
                    mod_date: 0,
                    comp_size,
                    uncomp_size,
                    local_off,
                    is_dir: false,
                };
                extract_zip_entry(&self.data, &e, max)
            }
        }
    }
}
