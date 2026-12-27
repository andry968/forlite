//! Lightweight signature carver: scan a logical `View` for JPEG, PNG, PDF,
//! and ZIP files and dump each complete match into an output directory.
//!
//! This is not a filesystem-aware recovery tool. It is a fast first pass over
//! raw bytes (or a logical volume view) that finds intact file signatures and
//! writes them out with their source offsets.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::view::View;

#[derive(Debug, Clone)]
pub struct CarveOpts {
    /// Scan chunk size in bytes.
    pub chunk: usize,
    /// Maximum size of a single carved file.
    pub max_file_size: usize,
    /// Maximum number of files to carve in one run.
    pub max_files: usize,
    /// Stop after writing this many bytes in total.
    pub max_total_bytes: u64,
}

impl Default for CarveOpts {
    fn default() -> Self {
        Self {
            chunk: 4 * 1024 * 1024,
            max_file_size: 64 * 1024 * 1024,
            max_files: 5000,
            max_total_bytes: 512 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarvedFile {
    pub kind: String,
    pub ext: String,
    pub offset: u64,
    pub size: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CarveReport {
    pub scanned_bytes: u64,
    pub files: Vec<CarvedFile>,
    pub total_bytes: u64,
    pub truncated: bool,
}

/// Satu temuan carve tanpa menulis file (dipakai API/UI preview, M11).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarvedHit {
    pub kind: String,
    pub ext: String,
    pub offset: u64,
    pub size: u64,
}

/// Hasil scan signature tanpa menulis ke disk.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CarveIndex {
    pub scanned_bytes: u64,
    pub files: Vec<CarvedHit>,
    pub total_bytes: u64,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Jpeg,
    Png,
    Pdf,
    Zip,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpg",
            Kind::Png => "png",
            Kind::Pdf => "pdf",
            Kind::Zip => "zip",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpg",
            Kind::Png => "png",
            Kind::Pdf => "pdf",
            Kind::Zip => "zip",
        }
    }
    fn from_str(s: &str) -> Option<Kind> {
        match s.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "image/jpeg" => Some(Kind::Jpeg),
            "png" | "image/png" => Some(Kind::Png),
            "pdf" | "application/pdf" => Some(Kind::Pdf),
            "zip" | "application/zip" => Some(Kind::Zip),
            _ => None,
        }
    }
}

const SIGNATURES: &[(Kind, &[u8])] = &[
    (Kind::Jpeg, &[0xFF, 0xD8, 0xFF]),
    (Kind::Png, &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]),
    (Kind::Pdf, b"%PDF-"),
    (Kind::Zip, b"PK\x03\x04"),
];

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Return the end offset (exclusive) of the file, or None if the end marker
/// has not been seen yet in `data`.
fn find_end(kind: Kind, data: &[u8], from: usize) -> Option<usize> {
    let from = from.min(data.len());
    match kind {
        Kind::Jpeg => find_bytes(&data[from..], &[0xFF, 0xD9]).map(|i| from + i + 2),
        Kind::Png => {
            // IEND chunk: 4-byte length (0), "IEND", 4-byte CRC.
            if let Some(i) = find_bytes(&data[from..], b"IEND") {
                let end = from + i + 4 + 4;
                if end <= data.len() {
                    return Some(end);
                }
            }
            None
        }
        Kind::Pdf => find_bytes(&data[from..], b"%%EOF").map(|i| from + i + 5),
        Kind::Zip => {
            // End of central directory: PK\x05\x06 + 18 bytes + comment length.
            let pos = from;
            loop {
                let Some(i) = find_bytes(&data[pos..], b"PK\x05\x06") else {
                    return None;
                };
                let idx = pos + i;
                if idx + 22 > data.len() {
                    return None;
                }
                let comment = u16::from_le_bytes([data[idx + 20], data[idx + 21]]) as usize;
                let end = idx + 22 + comment;
                if end > data.len() {
                    return None;
                }
                return Some(end);
            }
        }
    }
}

fn read_view(view: &View, off: u64, buf: &mut [u8]) -> usize {
    let mut got = 0usize;
    while got < buf.len() {
        match view.read_at(off + got as u64, &mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => break,
        }
    }
    got
}

/// Extract one file starting at `start`; returns the complete bytes and size
/// or None if the end marker was not found inside the limits.
fn extract(view: &View, start: u64, kind: Kind, max_file_size: usize) -> Option<Vec<u8>> {
    let mut data: Vec<u8> = Vec::new();
    let mut scan_from = 0usize;
    let block = 512 * 1024usize;
    loop {
        if data.len() >= max_file_size {
            break;
        }
        let want = block.min(max_file_size - data.len());
        let old_len = data.len();
        data.resize(old_len + want, 0);
        let got = read_view(view, start + old_len as u64, &mut data[old_len..]);
        data.truncate(old_len + got);
        if got == 0 {
            break;
        }
        let search_start = scan_from.saturating_sub(8);
        if let Some(end) = find_end(kind, &data, search_start) {
            if end <= max_file_size {
                data.truncate(end);
                return Some(data);
            }
            return None;
        }
        scan_from = data.len();
        if got < want {
            break;
        }
    }
    // One last check at EOF.
    if let Some(end) = find_end(kind, &data, scan_from.saturating_sub(8)) {
        if end <= max_file_size {
            data.truncate(end);
            return Some(data);
        }
    }
    None
}

fn write_carved(out_dir: &Path, counter: usize, kind: Kind, offset: u64, data: &[u8]) -> Result<PathBuf> {
    let name = format!("{:05}_{}_{}.{}", counter, kind.name(), offset, kind.ext());
    let path = out_dir.join(name);
    let tmp = out_dir.join(format!(".{}.part", path.file_name().unwrap().to_string_lossy()));
    {
        let mut f = File::create(&tmp)
            .with_context(|| format!("cannot create {}", tmp.display()))?;
        f.write_all(data)?;
        f.flush()?;
    }
    fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Scan `view` for complete JPEG/PNG/PDF/ZIP files and return their offsets
/// and sizes without writing anything (native Rust only, M11).
pub fn scan(view: &View, opts: &CarveOpts) -> Result<CarveIndex> {
    let mut report = CarveIndex::default();
    let total = view.size;
    if total == 0 {
        return Ok(report);
    }
    let chunk = opts.chunk.max(64 * 1024);
    let max_sig = SIGNATURES.iter().map(|(_, s)| s.len()).max().unwrap_or(1);
    let overlap = max_sig.saturating_sub(1);
    let mut buf = vec![0u8; chunk];
    let mut pos = 0u64;
    let mut skip_until = 0u64;
    'outer: loop {
        let want = chunk.min((total - pos) as usize);
        if want == 0 {
            break;
        }
        let got = read_view(view, pos, &mut buf[..want]);
        if got == 0 {
            break;
        }
        report.scanned_bytes += got as u64;
        let slice = &buf[..got];
        let mut candidates: Vec<(u64, Kind, usize)> = Vec::new();
        for &(kind, sig) in SIGNATURES {
            if sig.len() > slice.len() {
                continue;
            }
            let mut search = 0usize;
            while search + sig.len() <= slice.len() {
                let Some(i) = find_bytes(&slice[search..], sig) else {
                    break;
                };
                let idx = search + i;
                candidates.push((pos + idx as u64, kind, idx));
                search = idx + 1;
            }
        }
        candidates.sort_by_key(|c| (c.0, c.2));
        for (off, kind, _) in candidates {
            if off < skip_until {
                continue;
            }
            if report.files.len() >= opts.max_files {
                report.truncated = true;
                break 'outer;
            }
            if report.total_bytes >= opts.max_total_bytes {
                report.truncated = true;
                break 'outer;
            }
            let Some(data) = extract(view, off, kind, opts.max_file_size) else {
                continue;
            };
            if data.len() < 4 {
                continue;
            }
            if report.total_bytes + data.len() as u64 > opts.max_total_bytes {
                report.truncated = true;
                break 'outer;
            }
            report.total_bytes += data.len() as u64;
            report.files.push(CarvedHit {
                kind: kind.name().to_string(),
                ext: kind.ext().to_string(),
                offset: off,
                size: data.len() as u64,
            });
            skip_until = off + data.len() as u64;
            if report.files.len() >= opts.max_files {
                report.truncated = true;
                break 'outer;
            }
        }
        let end = pos + got as u64;
        if end >= total {
            break;
        }
        let advance = (got as u64).saturating_sub(overlap as u64);
        if advance == 0 {
            break;
        }
        pos += advance;
    }
    Ok(report)
}

/// Re-read one carved file at `offset` from the logical view. `kind` accepts
/// `jpg`/`png`/`pdf`/`zip` (or MIME aliases).
pub fn extract_at(view: &View, offset: u64, kind: &str, max_file_size: usize) -> Result<Vec<u8>> {
    let k = Kind::from_str(kind).with_context(|| format!("unsupported carve kind `{kind}`"))?;
    if offset >= view.size {
        bail!("offset {offset} is outside the volume ({} bytes)", view.size);
    }
    match extract(view, offset, k, max_file_size) {
        Some(data) if data.len() >= 4 => Ok(data),
        _ => bail!("no complete {} file at offset {offset}", k.name()),
    }
}

/// Export one carved file to a folder on the host, with overwrite guard.
/// Never writes into the evidence view.
pub fn export_at(
    view: &View,
    offset: u64,
    kind: &str,
    dest_dir: &Path,
    overwrite: bool,
) -> Result<PathBuf> {
    let k = Kind::from_str(kind).with_context(|| format!("unsupported carve kind `{kind}`"))?;
    if !dest_dir.is_dir() {
        bail!("destination is not a directory: {}", dest_dir.display());
    }
    let root = crate::paths::clean_canonical(
        fs::canonicalize(dest_dir)
            .with_context(|| format!("cannot access destination {}", dest_dir.display()))?,
    );
    let data = extract(view, offset, k, 64 * 1024 * 1024)
        .filter(|d| d.len() >= 4)
        .ok_or_else(|| anyhow::anyhow!("no complete {} file at offset {offset}", k.name()))?;
    let target = root.join(format!("carved_{:x}.{}", offset, k.ext()));
    if target.exists() && !overwrite {
        bail!(
            "target already exists: {} (confirm overwrite to replace)",
            target.display()
        );
    }
    fs::write(&target, &data)
        .with_context(|| format!("cannot write {}", target.display()))?;
    Ok(target)
}

/// Scan `view` from offset 0 and carve files into `out_dir`.
pub fn carve(view: &View, out_dir: &Path, opts: &CarveOpts) -> Result<CarveReport> {
    fs::create_dir_all(out_dir)
        .with_context(|| format!("cannot create output directory {}", out_dir.display()))?;
    let mut report = CarveReport::default();
    let total = view.size;
    if total == 0 {
        return Ok(report);
    }
    let chunk = opts.chunk.max(64 * 1024);
    let max_sig = SIGNATURES.iter().map(|(_, s)| s.len()).max().unwrap_or(1);
    let overlap = max_sig.saturating_sub(1);
    let mut buf = vec![0u8; chunk];
    let mut pos = 0u64;
    let mut skip_until = 0u64;
    let mut counter = 0usize;
    loop {
        let want = chunk.min((total - pos) as usize);
        if want == 0 {
            break;
        }
        let got = read_view(view, pos, &mut buf[..want]);
        if got == 0 {
            break;
        }
        report.scanned_bytes += got as u64;
        let slice = &buf[..got];
        // Collect candidate starts in this chunk, in offset order, then process.
        let mut candidates: Vec<(u64, Kind, usize)> = Vec::new();
        for &(kind, sig) in SIGNATURES {
            if sig.len() > slice.len() {
                continue;
            }
            let mut search = 0usize;
            while search + sig.len() <= slice.len() {
                let Some(i) = find_bytes(&slice[search..], sig) else {
                    break;
                };
                let idx = search + i;
                // For JPEG, the first bytes are FFD8FF plus more header bytes;
                // any FFD8FF is accepted as a start.
                candidates.push((pos + idx as u64, kind, idx));
                search = idx + 1;
            }
        }
        candidates.sort_by_key(|c| (c.0, c.2));
        for (off, kind, _) in candidates {
            if off < skip_until {
                continue;
            }
            if report.files.len() >= opts.max_files {
                report.truncated = true;
                break;
            }
            if report.total_bytes >= opts.max_total_bytes {
                report.truncated = true;
                break;
            }
            let Some(data) = extract(view, off, kind, opts.max_file_size) else {
                continue;
            };
            if data.len() < 4 {
                continue;
            }
            if report.total_bytes + data.len() as u64 > opts.max_total_bytes {
                report.truncated = true;
                break;
            }
            let remaining = (opts.max_total_bytes - report.total_bytes) as usize;
            let write_data: &[u8] = if data.len() > remaining {
                report.truncated = true;
                &data[..remaining]
            } else {
                &data[..]
            };
            if write_data.len() < 4 {
                report.truncated = true;
                break;
            }
            let path = write_carved(out_dir, counter, kind, off, write_data)?;
            counter += 1;
            report.total_bytes += write_data.len() as u64;
            report.files.push(CarvedFile {
                kind: kind.name().to_string(),
                ext: kind.ext().to_string(),
                offset: off,
                size: write_data.len() as u64,
                path: path.to_string_lossy().to_string(),
            });
            skip_until = off + data.len() as u64;
            if report.truncated {
                break;
            }
        }
        if report.truncated && report.files.len() >= opts.max_files {
            break;
        }
        if report.truncated && report.total_bytes >= opts.max_total_bytes {
            break;
        }
        let end = pos + got as u64;
        if end >= total {
            break;
        }
        let advance = (got as u64).saturating_sub(overlap as u64);
        if advance == 0 {
            break;
        }
        pos += advance;
    }
    Ok(report)
}
