//! File inspector (M6): type/MIME detection, metadata parsers, streaming
//! SHA-256 + MD5 hashing, and printable string extraction (M7).

use std::io::Read;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::archive;
use crate::view::View;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeInfo {
    pub file_type: String,
    pub mime: String,
    /// text | image | archive | document | binary
    pub category: String,
    /// Contextual preview tab: image | archive | document | none
    pub viewer: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataReport {
    pub source: String,
    pub entries: Vec<MetaEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrHit {
    pub offset: u64,
    pub encoding: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StringsResult {
    pub strings: Vec<StrHit>,
    pub scanned_bytes: u64,
    pub truncated: bool,
}

fn ext_of(name: &str) -> String {
    name.rsplit('.')
        .next()
        .filter(|_| name.contains('.'))
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn looks_text_buf(b: &[u8]) -> bool {
    if b.is_empty() {
        return true;
    }
    let head = &b[..b.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    let printable = head
        .iter()
        .filter(|&&c| c == b'\n' || c == b'\r' || c == b'\t' || (0x20..0x7f).contains(&c))
        .count();
    printable * 100 / head.len() >= 90
}

fn t(file_type: &str, mime: &str, category: &str, viewer: Option<&str>) -> TypeInfo {
    TypeInfo {
        file_type: file_type.to_string(),
        mime: mime.to_string(),
        category: category.to_string(),
        viewer: viewer.map(|s| s.to_string()),
    }
}

/// Detect a human type, MIME type, category and contextual viewer from magic
/// bytes and the file name.
pub fn detect_type(name: &str, head: &[u8]) -> TypeInfo {
    let ext = ext_of(name);
    let starts = |sig: &[u8]| head.len() >= sig.len() && &head[..sig.len()] == sig;

    if starts(b"\x89PNG\r\n\x1a\n") {
        return t("PNG image", "image/png", "image", Some("image"));
    }
    if head.len() >= 3 && head[0] == 0xFF && head[1] == 0xD8 && head[2] == 0xFF {
        return t("JPEG image", "image/jpeg", "image", Some("image"));
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return t("GIF image", "image/gif", "image", Some("image"));
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return t("WebP image", "image/webp", "image", Some("image"));
    }
    if starts(b"BM") && head.len() >= 14 {
        return t("BMP image", "image/bmp", "image", Some("image"));
    }
    if starts(b"II*\0") || starts(b"MM\0*") {
        return t("TIFF image", "image/tiff", "image", Some("image"));
    }
    if starts(b"%PDF-") {
        return t("PDF document", "application/pdf", "document", Some("document"));
    }
    if starts(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        let label = match ext.as_str() {
            "doc" => "Legacy Word document (OLE)",
            "xls" => "Legacy Excel workbook (OLE)",
            "ppt" => "Legacy PowerPoint presentation (OLE)",
            _ => "OLE compound document",
        };
        return t(label, "application/x-ole-storage", "document", Some("document"));
    }
    if starts(b"SQLite format 3\0") {
        return t("SQLite database", "application/vnd.sqlite3", "binary", None);
    }
    if starts(b"\x7fELF") {
        return t("ELF executable", "application/x-executable", "binary", None);
    }
    if starts(b"MZ") && head.len() >= 64 {
        return t(
            "PE executable",
            "application/vnd.microsoft.portable-executable",
            "binary",
            None,
        );
    }
    if starts(b"7z\xbc\xaf\x27\x1c") {
        return t("7-Zip archive", "application/x-7z-compressed", "archive", Some("archive"));
    }
    if starts(b"Rar!") {
        return t("RAR archive", "application/vnd.rar", "archive", Some("archive"));
    }
    if archive::is_zip(head) {
        // OOXML documents are ZIP containers; prefer the extension first,
        // then look for member names in the head bytes.
        let has = |pat: &[u8]| {
            head.windows(pat.len())
                .any(|w| w.eq_ignore_ascii_case(pat))
        };
        if ext == "docx" || has(b"word/document.xml") {
            return t(
                "Word document (OOXML)",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                "document",
                Some("document"),
            );
        }
        if ext == "xlsx" || has(b"xl/workbook.xml") {
            return t(
                "Excel workbook (OOXML)",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "document",
                Some("document"),
            );
        }
        if ext == "pptx" || has(b"ppt/presentation.xml") {
            return t(
                "PowerPoint presentation (OOXML)",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                "document",
                Some("document"),
            );
        }
        return t("ZIP archive", "application/zip", "archive", Some("archive"));
    }
    if starts(b"\x1f\x8b") {
        if ext == "tgz" || name.to_ascii_lowercase().ends_with(".tar.gz") {
            return t("gzip-compressed TAR archive", "application/gzip", "archive", Some("archive"));
        }
        return t("gzip compressed data", "application/gzip", "archive", Some("archive"));
    }
    if starts(b"\xfd7zXZ\0") {
        if name.to_ascii_lowercase().ends_with(".tar.xz") || ext == "txz" {
            return t("xz-compressed TAR archive", "application/x-xz", "archive", Some("archive"));
        }
        return t("xz compressed data", "application/x-xz", "archive", Some("archive"));
    }
    if starts(&[0x28, 0xb5, 0x2f, 0xfd]) {
        if name.to_ascii_lowercase().ends_with(".tar.zst") || ext == "tzst" {
            return t("zstd-compressed TAR archive", "application/zstd", "archive", Some("archive"));
        }
        return t("zstd compressed data", "application/zstd", "archive", Some("archive"));
    }
    if head.len() >= 512 && &head[257..262] == b"ustar" {
        return t("TAR archive", "application/x-tar", "archive", Some("archive"));
    }
    // SVG must be checked before generic text; render via <img> only.
    if ext == "svg" || (looks_text_buf(head) && contains_ci(head, b"<svg")) {
        return t("SVG image", "image/svg+xml", "image", Some("image"));
    }
    if looks_text_buf(head) {
        let (ft, mime) = match ext.as_str() {
            "json" => ("JSON text", "application/json"),
            "xml" => ("XML document", "text/xml"),
            "html" | "htm" => ("HTML document", "text/html"),
            "md" | "markdown" => ("Markdown text", "text/markdown"),
            "csv" => ("CSV text", "text/csv"),
            "css" => ("CSS stylesheet", "text/css"),
            "js" | "mjs" => ("JavaScript source", "text/javascript"),
            "sh" | "bash" => ("Shell script", "text/x-shellscript"),
            "py" => ("Python source", "text/x-python"),
            "rs" => ("Rust source", "text/x-rust"),
            "c" | "h" => ("C source", "text/x-c"),
            "txt" | "log" | "" => ("Plain text", "text/plain"),
            _ => ("Plain text", "text/plain"),
        };
        return t(ft, mime, "text", None);
    }
    let (ft, mime) = match ext.as_str() {
        "zip" => ("ZIP archive", "application/zip"),
        "tar" => ("TAR archive", "application/x-tar"),
        "gz" => ("gzip compressed data", "application/gzip"),
        "xz" => ("xz compressed data", "application/x-xz"),
        "zst" => ("zstd compressed data", "application/zstd"),
        "exe" | "dll" => ("PE executable", "application/vnd.microsoft.portable-executable"),
        _ => ("Binary data", "application/octet-stream"),
    };
    let viewer = match ext.as_str() {
        "zip" | "tar" | "gz" | "xz" | "zst" | "tgz" | "txz" | "tzst" => Some("archive"),
        _ => None,
    };
    t(ft, mime, if viewer.is_some() { "archive" } else { "binary" }, viewer)
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

// ---------------- streaming hash (SHA-256 + SHA-1 + MD5) ----------------

pub fn hash_view(view: &View<'_>, size: u64) -> Result<(String, String, String)> {
    let mut sha = Sha256::new();
    let mut sha1 = Sha1::new();
    let mut md5 = Md5::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut pos = 0u64;
    while pos < size {
        let want = buf.len().min((size - pos) as usize);
        let mut got = 0usize;
        while got < want {
            let n = view
                .read_at(pos + got as u64, &mut buf[got..want])
                .with_context(|| format!("cannot read bytes at offset {}", pos + got as u64))?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if got == 0 {
            break;
        }
        sha.update(&buf[..got]);
        sha1.update(&buf[..got]);
        md5.update(&buf[..got]);
        pos += got as u64;
    }
    let sha_hex: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let sha1_hex: String = sha1.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((sha_hex, sha1_hex, md5.finish_hex()))
}

/// Small RFC 1321 MD5 implementation (avoids an extra crate).
pub struct Md5 {
    state: [u32; 4],
    buf: [u8; 64],
    buf_len: usize,
    len: u64,
}

impl Md5 {
    pub fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buf: [0; 64],
            buf_len: 0,
            len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.process(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.process(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn process(&mut self, block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
            5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
            0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
            0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
            0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
            0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
            0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
            0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
            0xeb86d391,
        ];
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            let x = a
                .wrapping_add(f)
                .wrapping_add(K[i])
                .wrapping_add(m[g]);
            b = b.wrapping_add(x.rotate_left(S[i]));
            a = tmp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }

    pub fn finish_hex(mut self) -> String {
        let bit_len = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        let mut pad = [0u8; 64];
        let rem = self.buf_len;
        let zeros = if rem <= 56 { 56 - rem } else { 120 - rem };
        if zeros > 0 {
            pad[..zeros].fill(0);
            self.update(&pad[..zeros]);
        }
        let len_bytes = bit_len.to_le_bytes();
        self.update(&len_bytes);
        let mut out = String::with_capacity(32);
        for w in self.state {
            for b in w.to_le_bytes() {
                out.push_str(&format!("{b:02x}"));
            }
        }
        out
    }
}

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------- metadata parsers ----------------

/// Parse native metadata (EXIF/PNG/PDF/OOXML), with optional `exiftool`
/// fallback for unrecognised formats when the binary is installed.
pub fn parse_metadata(name: &str, bytes: &[u8]) -> MetadataReport {
    let mut entries: Vec<MetaEntry> = Vec::new();
    let mut source = "native".to_string();
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        parse_png(bytes, &mut entries);
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        parse_jpeg(bytes, &mut entries);
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        parse_tiff(bytes, 0, "", &mut entries, 0);
    } else if bytes.starts_with(b"%PDF-") {
        parse_pdf(bytes, &mut entries);
    } else if archive::is_zip(bytes)
        && ["docx", "xlsx", "pptx"]
            .contains(&ext_of(name).as_str())
        || archive::is_zip(bytes)
            && archive::zip_read_by_name(bytes, "docProps/core.xml", 1024).ok().flatten().is_some()
    {
        parse_ooxml_meta(bytes, &mut entries);
    }
    if entries.is_empty() && !looks_text_buf(&bytes[..bytes.len().min(4096)]) {
        if let Some(mut e) = exiftool_fallback(name, bytes) {
            entries.append(&mut e);
            source = "exiftool".into();
        }
    }
    MetadataReport { source, entries }
}

fn push(entries: &mut Vec<MetaEntry>, key: &str, value: impl Into<String>) {
    if entries.len() >= 300 {
        return;
    }
    let value = value.into();
    let value = value.trim_matches('\0').trim().to_string();
    if value.is_empty() {
        return;
    }
    entries.push(MetaEntry {
        key: key.to_string(),
        value,
    });
}

fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}

fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn parse_png(b: &[u8], entries: &mut Vec<MetaEntry>) {
    push(entries, "Format", "PNG");
    let mut pos = 8usize;
    while pos + 12 <= b.len() {
        let len = be32(b, pos) as usize;
        let ctype = &b[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(len);
        if data_end + 4 > b.len() {
            break;
        }
        let d = &b[data_start..data_end];
        match ctype {
            b"IHDR" if d.len() >= 13 => {
                push(entries, "Image.Width", be32(d, 0).to_string());
                push(entries, "Image.Height", be32(d, 4).to_string());
                push(entries, "PNG.BitDepth", d[8].to_string());
                let color = match d[9] {
                    0 => "Grayscale",
                    2 => "RGB",
                    3 => "Palette",
                    4 => "Grayscale with alpha",
                    6 => "RGBA",
                    _ => "Other",
                };
                push(entries, "PNG.ColorType", color);
                push(entries, "Image.Interlace", if d[12] != 0 { "true" } else { "false" });
            }
            b"pHYs" if d.len() >= 9 => {
                let x = be32(d, 0);
                let y = be32(d, 4);
                let unit = if d[8] == 1 { "px/m" } else { "aspect" };
                push(entries, "PNG.PixelsPerUnitX", format!("{x} {unit}"));
                push(entries, "PNG.PixelsPerUnitY", format!("{y} {unit}"));
            }
            b"tEXt" => {
                if let Some(nul) = d.iter().position(|&c| c == 0) {
                    let k = String::from_utf8_lossy(&d[..nul]).to_string();
                    let v = String::from_utf8_lossy(&d[nul + 1..]).to_string();
                    push(entries, &format!("PNG.Text.{k}"), v);
                }
            }
            b"zTXt" => {
                if let Some(nul) = d.iter().position(|&c| c == 0) {
                    let k = String::from_utf8_lossy(&d[..nul]).to_string();
                    if d.len() > nul + 2 {
                        let z = flate2::read::ZlibDecoder::new(&d[nul + 2..]);
                        let mut v = String::new();
                        let _ = z.take(4096).read_to_string(&mut v);
                        push(entries, &format!("PNG.Text.{k}"), v);
                    }
                }
            }
            b"iTXt" => {
                if let Some(nul) = d.iter().position(|&c| c == 0) {
                    let k = String::from_utf8_lossy(&d[..nul]).to_string();
                    let rest = &d[nul + 1..];
                    // comp flag, comp method, language\0, translated\0, text
                    if rest.len() > 2 {
                        let compressed = rest[0] == 1;
                        let after = &rest[2..];
                        if let Some(l0) = after.iter().position(|&c| c == 0) {
                            let after = &after[l0 + 1..];
                            if let Some(l1) = after.iter().position(|&c| c == 0) {
                                let text = &after[l1 + 1..];
                                if compressed {
                                    let z = flate2::read::ZlibDecoder::new(text);
                                    let mut v = String::new();
                                    let _ = z.take(4096).read_to_string(&mut v);
                                    push(entries, &format!("PNG.Text.{k}"), v);
                                } else {
                                    push(
                                        entries,
                                        &format!("PNG.Text.{k}"),
                                        String::from_utf8_lossy(text),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            b"tIME" if d.len() >= 7 => {
                push(
                    entries,
                    "PNG.ModificationTime",
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                        be16(d, 0),
                        d[2],
                        d[3],
                        d[4],
                        d[5],
                        d[6]
                    ),
                );
            }
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }
}

fn tiff_fmt_value(
    b: &[u8],
    tiff_start: usize,
    base_endian: bool,
    typ: u16,
    count: u32,
    val_off: usize,
) -> Option<String> {
    let r16 = |o: usize| -> Option<u16> {
        if base_endian {
            Some(u16::from_le_bytes([*b.get(o)?, *b.get(o + 1)?]))
        } else {
            Some(be16(b, o))
        }
    };
    let r32 = |o: usize| -> Option<u32> {
        if base_endian {
            Some(u32::from_le_bytes([
                *b.get(o)?,
                *b.get(o + 1)?,
                *b.get(o + 2)?,
                *b.get(o + 3)?,
            ]))
        } else {
            Some(be32(b, o))
        }
    };
    let size = match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    };
    let total = size * count as usize;
    let data_off = if total <= 4 {
        val_off
    } else {
        let rel = r32(val_off)? as usize;
        tiff_start.checked_add(rel)?
    };
    if data_off.checked_add(total)? > b.len() {
        return None;
    }
    let d = &b[data_off..data_off + total];
    match typ {
        2 => {
            let s = String::from_utf8_lossy(d);
            Some(s.trim_matches('\0').trim().to_string())
        }
        1 | 7 => {
            let vals: Vec<String> = d.iter().take(16).map(|v| v.to_string()).collect();
            Some(vals.join(", "))
        }
        3 => {
            let mut out = Vec::new();
            for i in 0..(count as usize).min(16) {
                let v = r16(data_off + i * 2)?;
                out.push(v.to_string());
            }
            Some(out.join(", "))
        }
        4 | 9 => {
            let mut out = Vec::new();
            for i in 0..(count as usize).min(16) {
                let v = r32(data_off + i * 4)?;
                out.push(v.to_string());
            }
            Some(out.join(", "))
        }
        5 | 10 => {
            let mut out = Vec::new();
            for i in 0..(count as usize).min(8) {
                let n = r32(data_off + i * 8)?;
                let den = r32(data_off + i * 8 + 4)?;
                if den == 0 {
                    out.push(format!("{n}/0"));
                } else {
                    out.push(format!("{n}/{den}"));
                }
            }
            Some(out.join(", "))
        }
        _ => None,
    }
}

fn tiff_tag_name(tag: u16) -> Option<&'static str> {
    Some(match tag {
        0x0100 => "ImageWidth",
        0x0101 => "ImageLength",
        0x0102 => "BitsPerSample",
        0x0103 => "Compression",
        0x0106 => "PhotometricInterpretation",
        0x010e => "ImageDescription",
        0x010f => "Make",
        0x0110 => "Model",
        0x0112 => "Orientation",
        0x011a => "XResolution",
        0x011b => "YResolution",
        0x011c => "PlanarConfiguration",
        0x0128 => "ResolutionUnit",
        0x0131 => "Software",
        0x0132 => "DateTime",
        0x013b => "Artist",
        0x0213 => "YCbCrPositioning",
        0x8298 => "Copyright",
        0x829a => "ExposureTime",
        0x829d => "FNumber",
        0x8769 => "ExifIFDPointer",
        0x8822 => "ExposureProgram",
        0x8825 => "GPSInfoIFDPointer",
        0x8827 => "ISOSpeedRatings",
        0x9000 => "ExifVersion",
        0x9003 => "DateTimeOriginal",
        0x9004 => "DateTimeDigitized",
        0x9201 => "ShutterSpeedValue",
        0x9202 => "ApertureValue",
        0x9204 => "ExposureBiasValue",
        0x9207 => "MeteringMode",
        0x9209 => "Flash",
        0x920a => "FocalLength",
        0x9286 => "UserComment",
        0xa000 => "FlashpixVersion",
        0xa001 => "ColorSpace",
        0xa002 => "ExifImageWidth",
        0xa003 => "ExifImageHeight",
        0xa005 => "InteroperabilityIFDPointer",
        0xa402 => "ExposureMode",
        0xa403 => "WhiteBalance",
        0xa405 => "FocalLengthIn35mmFilm",
        0xa434 => "LensModel",
        0xa431 => "BodySerialNumber",
        0x0000 => "GPSVersionID",
        0x0001 => "GPSLatitudeRef",
        0x0002 => "GPSLatitude",
        0x0003 => "GPSLongitudeRef",
        0x0004 => "GPSLongitude",
        0x0005 => "GPSAltitudeRef",
        0x0006 => "GPSAltitude",
        _ => return None,
    })
}

fn parse_tiff(b: &[u8], tiff_start: usize, prefix: &str, entries: &mut Vec<MetaEntry>, depth: usize) {
    if depth > 3 || tiff_start + 8 > b.len() {
        return;
    }
    let le = &b[tiff_start..tiff_start + 2] == b"II";
    let r32 = |o: usize| -> Option<u32> {
        let s = b.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let Some(ifd_rel) = r32(tiff_start + 4) else {
        return;
    };
    parse_ifd(b, tiff_start, le, tiff_start + ifd_rel as usize, prefix, entries, depth);
}

fn parse_ifd(
    b: &[u8],
    tiff_start: usize,
    le: bool,
    mut ifd: usize,
    prefix: &str,
    entries: &mut Vec<MetaEntry>,
    depth: usize,
) {
    if depth > 3 {
        return;
    }
    let r16 = |o: usize| -> Option<u16> {
        let s = b.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let r32 = |o: usize| -> Option<u32> {
        let s = b.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let mut visited = 0;
    loop {
        if visited > 8 || ifd + 2 > b.len() {
            break;
        }
        visited += 1;
        let Some(n) = r16(ifd) else { break };
        let mut p = ifd + 2;
        for _ in 0..n as usize {
            if p + 12 > b.len() {
                break;
            }
            let tag = r16(p).unwrap_or(0);
            let typ = r16(p + 2).unwrap_or(0);
            let count = r32(p + 4).unwrap_or(0);
            let name = tiff_tag_name(tag);
            let val = tiff_fmt_value(b, tiff_start, le, typ, count, p + 8);
            if let (Some(name), Some(val)) = (name, val) {
                if tag == 0x8769 || tag == 0x8825 {
                    if let Ok(sub_rel) = val.parse::<u32>() {
                        let sub = tiff_start + sub_rel as usize;
                        parse_ifd(
                            b,
                            tiff_start,
                            le,
                            sub,
                            if tag == 0x8769 { "Exif." } else { "GPS." },
                            entries,
                            depth + 1,
                        );
                    }
                } else if !val.is_empty() {
                    let key = if prefix.is_empty() {
                        format!("TIFF.{name}")
                    } else {
                        format!("{prefix}{name}")
                    };
                    push(entries, &key, val);
                }
            }
            p += 12;
        }
        let Some(next_rel) = r32(ifd + 2 + n as usize * 12) else {
            break;
        };
        if next_rel == 0 {
            break;
        }
        ifd = tiff_start + next_rel as usize;
    }
}

fn parse_jpeg(b: &[u8], entries: &mut Vec<MetaEntry>) {
    push(entries, "Format", "JPEG");
    let mut pos = 2usize;
    while pos + 4 <= b.len() {
        if b[pos] != 0xFF {
            pos += 1;
            continue;
        }
        let mut marker = b[pos + 1];
        while marker == 0xFF && pos + 2 < b.len() {
            pos += 1;
            marker = b[pos + 1];
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            pos += 2;
            continue;
        }
        if pos + 4 > b.len() {
            break;
        }
        let len = be16(b, pos + 2) as usize;
        if len < 2 || pos + 2 + len > b.len() {
            break;
        }
        let seg = &b[pos + 4..pos + 2 + len];
        if marker == 0xE1 && seg.starts_with(b"Exif\0\0") && seg.len() > 6 {
            parse_tiff(&seg[6..], 0, "Exif.", entries, 0);
        } else if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3) && seg.len() >= 5 {
            push(entries, "JPEG.ImageHeight", be16(seg, 1).to_string());
            push(entries, "JPEG.ImageWidth", be16(seg, 3).to_string());
            push(entries, "JPEG.BitDepth", seg[0].to_string());
        }
        pos += 2 + len;
    }
}

fn parse_pdf(b: &[u8], entries: &mut Vec<MetaEntry>) {
    push(entries, "Format", "PDF");
    if b.len() >= 8 {
        push(
            entries,
            "PDF.Version",
            String::from_utf8_lossy(&b[5..8]).trim().to_string(),
        );
    }
    let s: Vec<char> = b.iter().map(|&c| c as char).collect();
    let find_at = |from: usize, needle: &str| -> Option<usize> {
        let n: Vec<char> = needle.chars().collect();
        if n.is_empty() || from + n.len() > s.len() {
            return None;
        }
        (from..=s.len() - n.len()).find(|&i| s[i..i + n.len()] == n[..])
    };
    for key in [
        "Title", "Author", "Subject", "Keywords", "Creator", "Producer", "CreationDate", "ModDate",
    ] {
        if let Some(mut idx) = find_at(0, &format!("/{key}")) {
            // Take the first occurrence that is followed by a value token.
            for _ in 0..8 {
                let mut p = idx + 1 + key.len();
                while p < s.len() && s[p].is_whitespace() {
                    p += 1;
                }
                if p >= s.len() {
                    break;
                }
                let val = if s[p] == '(' {
                    let mut out = String::new();
                    let mut depth = 1usize;
                    p += 1;
                    while p < s.len() && depth > 0 {
                        let c = s[p];
                        if c == '\\' && p + 1 < s.len() {
                            p += 1;
                            let e = s[p];
                            match e {
                                'n' => out.push('\n'),
                                'r' => out.push('\r'),
                                't' => out.push('\t'),
                                'b' => out.push('\u{8}'),
                                'f' => out.push('\u{c}'),
                                _ => out.push(e),
                            }
                        } else if c == '(' {
                            depth += 1;
                            out.push(c);
                        } else if c == ')' {
                            depth -= 1;
                            if depth > 0 {
                                out.push(c);
                            }
                        } else {
                            out.push(c);
                        }
                        p += 1;
                    }
                    Some(out)
                } else if s[p] == '<' {
                    let mut hex = String::new();
                    p += 1;
                    while p < s.len() && s[p] != '>' {
                        if s[p].is_ascii_hexdigit() {
                            hex.push(s[p]);
                        }
                        p += 1;
                    }
                    let bytes: Vec<u8> = (0..hex.len() / 2)
                        .filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
                        .collect();
                    Some(String::from_utf8_lossy(&bytes).to_string())
                } else if s[p] == '/' {
                    let start = p;
                    while p < s.len() && !s[p].is_whitespace() && !"/[]<>()".contains(s[p]) {
                        p += 1;
                    }
                    Some(s[start..p].iter().collect::<String>())
                } else {
                    None
                };
                if let Some(v) = val {
                    let v = v.trim().to_string();
                    if !v.is_empty() && !v.starts_with('/') {
                        push(entries, &format!("PDF.{key}"), v);
                        break;
                    }
                }
                match find_at(idx + 1 + key.len(), &format!("/{key}")) {
                    Some(next) => idx = next,
                    None => break,
                }
            }
        }
    }
    // Count page objects ("/Type /Page" not followed by "s").
    let mut pages = 0usize;
    let mut from = 0usize;
    while let Some(i) = find_at(from, "/Type") {
        let mut p = i + 5;
        while p < s.len() && s[p].is_whitespace() {
            p += 1;
        }
        if p + 5 <= s.len() && s[p..p + 5].iter().collect::<String>() == "/Page" {
            let next = s.get(p + 5).copied().unwrap_or(' ');
            if !next.is_ascii_alphabetic() {
                pages += 1;
            }
        }
        from = i + 5;
    }
    if pages > 0 {
        push(entries, "PDF.Pages", pages.to_string());
    }
}

fn xml_elements(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    while let Some(lt) = xml[pos..].find('<') {
        let start = pos + lt;
        let Some(gt_rel) = xml[start..].find('>') else {
            break;
        };
        let gt = start + gt_rel;
        let head = &xml[start + 1..gt];
        if head.starts_with('/') || head.starts_with('?') || head.starts_with('!') || head.ends_with('/') {
            pos = gt + 1;
            continue;
        }
        let name = head.split_whitespace().next().unwrap_or("").to_string();
        let close = format!("</{name}>");
        let content_start = gt + 1;
        if let Some(close_rel) = xml[content_start..].find(&close) {
            let content = &xml[content_start..content_start + close_rel];
            if content.contains('<') {
                // Container element: descend so nested elements are visited.
                pos = content_start;
                continue;
            }
            let text = content
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'");
            if !text.trim().is_empty() {
                out.push((name, text.trim().to_string()));
            }
            pos = content_start + close_rel + close.len();
        } else {
            pos = gt + 1;
        }
        let _ = bytes;
    }
    out
}

fn parse_ooxml_meta(b: &[u8], entries: &mut Vec<MetaEntry>) {
    push(entries, "Format", "OOXML");
    let map = [
        ("title", "OOXML.Title"),
        ("subject", "OOXML.Subject"),
        ("creator", "OOXML.Creator"),
        ("keywords", "OOXML.Keywords"),
        ("description", "OOXML.Description"),
        ("lastModifiedBy", "OOXML.LastModifiedBy"),
        ("revision", "OOXML.Revision"),
        ("created", "OOXML.Created"),
        ("modified", "OOXML.Modified"),
        ("category", "OOXML.Category"),
        ("Application", "OOXML.Application"),
        ("AppVersion", "OOXML.AppVersion"),
        ("Company", "OOXML.Company"),
        ("Pages", "OOXML.Pages"),
        ("Words", "OOXML.Words"),
        ("Characters", "OOXML.Characters"),
        ("Paragraphs", "OOXML.Paragraphs"),
        ("Slides", "OOXML.Slides"),
        ("Notes", "OOXML.Notes"),
    ];
    for part in ["docProps/core.xml", "docProps/app.xml"] {
        if let Ok(Some(raw)) = archive::zip_read_by_name(b, part, 1024 * 1024) {
            let xml = String::from_utf8_lossy(&raw);
            for (name, value) in xml_elements(&xml) {
                let local = name.rsplit(':').next().unwrap_or(&name);
                if let Some((_, key)) = map.iter().find(|(k, _)| *k == local) {
                    push(entries, key, value);
                }
            }
        }
    }
}

fn exiftool_fallback(name: &str, bytes: &[u8]) -> Option<Vec<MetaEntry>> {
    use std::process::Command;
    let ext: String = ext_of(name).chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let tmp = std::env::temp_dir().join(format!(
        "forlite_meta_{}_{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        if ext.is_empty() { "bin" } else { &ext }
    ));
    std::fs::write(&tmp, &bytes[..bytes.len().min(16 * 1024 * 1024)]).ok()?;
    let out = Command::new("exiftool")
        .args(["-j", "-G1", "--File:*"])
        .arg(&tmp)
        .output();
    let _ = std::fs::remove_file(&tmp);
    let out = out.ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let obj = v.get(0)?.as_object()?;
    let mut entries = Vec::new();
    for (k, val) in obj {
        if entries.len() >= 150 {
            break;
        }
        let key = k
            .strip_prefix("EXIF:")
            .or_else(|| k.strip_prefix("File:"))
            .unwrap_or(k);
        if key.starts_with("SourceFile") || key.starts_with("Directory") || key.starts_with("FileName") {
            continue;
        }
        let s = match val {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string().trim_matches('"').to_string(),
        };
        entries.push(MetaEntry {
            key: key.to_string(),
            value: s,
        });
    }
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}

// ---------------- strings ----------------

fn printable_ascii(c: u8) -> bool {
    (0x20..0x7f).contains(&c)
}

/// Extract printable ASCII and UTF-16LE/BE strings from `bytes`.
pub fn extract_strings(bytes: &[u8], min_len: usize, max_count: usize, max_bytes: usize) -> StringsResult {
    let min_len = min_len.clamp(4, 32);
    let scan = &bytes[..bytes.len().min(max_bytes)];
    let mut hits: Vec<StrHit> = Vec::new();
    let mut truncated = bytes.len() > scan.len();

    // ASCII
    let mut i = 0usize;
    while i < scan.len() {
        if printable_ascii(scan[i]) {
            let start = i;
            while i < scan.len() && printable_ascii(scan[i]) {
                i += 1;
            }
            if i - start >= min_len {
                if hits.len() >= max_count {
                    truncated = true;
                    break;
                }
                hits.push(StrHit {
                    offset: start as u64,
                    encoding: "ascii".into(),
                    text: String::from_utf8_lossy(&scan[start..i]).to_string(),
                });
            }
        } else {
            i += 1;
        }
    }

    // UTF-16 LE / BE (ASCII subset in 2-byte code units)
    if hits.len() < max_count {
        for be in [false, true] {
            let mut p = 0usize;
            while p + 1 < scan.len() {
                let unit = |o: usize| -> Option<u8> {
                    let (lo, hi) = (scan[o], scan[o + 1]);
                    if be {
                        if lo == 0 && hi != 0 && printable_ascii(hi) {
                            Some(hi)
                        } else {
                            None
                        }
                    } else if lo != 0 && hi == 0 && printable_ascii(lo) {
                        Some(lo)
                    } else {
                        None
                    }
                };
                if let Some(_) = unit(p) {
                    let start = p;
                    let mut text = String::new();
                    while p + 1 < scan.len() {
                        if let Some(c) = unit(p) {
                            text.push(c as char);
                            p += 2;
                        } else {
                            break;
                        }
                    }
                    if text.len() >= min_len {
                        if hits.len() >= max_count {
                            truncated = true;
                            break;
                        }
                        hits.push(StrHit {
                            offset: start as u64,
                            encoding: if be { "utf-16be" } else { "utf-16le" }.into(),
                            text,
                        });
                    }
                } else {
                    p += 1;
                }
            }
            if hits.len() >= max_count {
                truncated = true;
                break;
            }
        }
    }
    hits.sort_by_key(|h| (h.offset, h.encoding.clone()));
    if hits.len() > max_count {
        hits.truncate(max_count);
        truncated = true;
    }
    StringsResult {
        strings: hits,
        scanned_bytes: scan.len() as u64,
        truncated,
    }
}
