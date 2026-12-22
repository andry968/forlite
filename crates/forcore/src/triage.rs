//! Triage CTF lintas source: cari flag di isi file, nama file, file terhapus,
//! dan scan byte logical volume (termasuk di dalam VDI/VMDK/LVM/LUKS).
//!
//! Semua pembacaan memakai `View` logical, jadi volume yang tidak linear atau
//! terenkripsi tetap dipindai setelah dibuka; volume LUKS terkunci dilewati
//! dengan catatan.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db, NodeRec, SourceRec, VolumeRec, KIND_FILE};
use crate::ext4::Ext4;
use crate::image::Image;
use crate::luks::{self, CryptCtx};
use crate::ops;
use crate::view::View;

pub const MAX_FLAGS: usize = 500;
pub const MAX_SUSPICIOUS: usize = 500;
pub const MAX_DELETED: usize = 500;
pub const MAX_MISMATCH: usize = 500;
pub const MAX_ENCRYPTED: usize = 500;
pub const MAX_INTERESTING: usize = 500;
pub const MAX_FLAG_LOCATIONS: usize = 16;
/// Batas head file yang dipindai untuk flag (byte).
pub const MAX_SCAN_FILE: usize = 8 * 1024 * 1024;
/// Chunk scan byte logical volume + overlap untuk token yang melintasi batas.
pub const RAW_CHUNK: usize = 4 * 1024 * 1024;
pub const RAW_OVERLAP: usize = 256;

#[derive(Debug, Clone, Default)]
pub struct TriageOpts {
    /// Batasi ke satu source.
    pub source_id: Option<i64>,
    /// Lewati scan byte logical volume (hanya file/nama).
    pub quick: bool,
    /// Passphrase LUKS (dipakai kalau kunci belum ada di `keys`).
    pub passphrase: Option<String>,
    /// Kunci LUKS yang sudah di-unlock (hanya di memori).
    pub keys: HashMap<i64, Arc<CryptCtx>>,
    /// Override rules interesting-file (None = rules bawaan).
    pub rules: Option<Vec<crate::forensics::InterestingRule>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TriageStats {
    pub volumes_scanned: u64,
    pub volumes_skipped: u64,
    pub files_scanned: u64,
    pub bytes_file_scanned: u64,
    pub bytes_raw_scanned: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlagLocation {
    /// `content`, `filename`, atau `raw`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<i64>,
    pub deleted: bool,
    /// Offset logical di volume (untuk temuan `raw`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// Offset di dalam file (untuk temuan `content`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_file_offset: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlagFinding {
    pub value: String,
    pub prefix: String,
    /// `high` = known flag prefix / strict raw match; `candidate` = unknown prefix pattern.
    #[serde(default = "default_confidence")]
    pub confidence: String,
    pub source_id: i64,
    pub volume_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<i64>,
    pub deleted: bool,
    /// Offset logical volume (dari scan byte) kalau ditemukan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_file_offset: Option<u64>,
    pub locations: Vec<FlagLocation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameFinding {
    pub path: String,
    pub name: String,
    pub node_id: i64,
    pub source_id: i64,
    pub volume_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    pub deleted: bool,
    pub size: i64,
    /// `flag`, `password`, `secret`, `credential`, `history`, `archive`.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MismatchFinding {
    pub path: String,
    pub name: String,
    pub node_id: i64,
    pub source_id: i64,
    pub volume_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    pub deleted: bool,
    pub size: i64,
    pub file_type: String,
    pub mime: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedFinding {
    pub path: String,
    pub name: String,
    pub node_id: i64,
    pub source_id: i64,
    pub volume_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    pub deleted: bool,
    pub size: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletedFinding {
    pub path: String,
    pub name: String,
    pub node_id: i64,
    pub source_id: i64,
    pub volume_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    pub size: i64,
    pub mtime: i64,
    pub inode: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriageReport {
    pub generated_at: i64,
    pub quick: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<i64>,
    pub flags: Vec<FlagFinding>,
    pub suspicious: Vec<NameFinding>,
    #[serde(default)]
    pub mismatch: Vec<MismatchFinding>,
    #[serde(default)]
    pub encrypted: Vec<EncryptedFinding>,
    #[serde(default)]
    pub interesting: Vec<NameFinding>,
    pub deleted: Vec<DeletedFinding>,
    pub notes: Vec<String>,
    pub stats: TriageStats,
}

fn default_confidence() -> String {
    "high".to_string()
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Body flag harus terlihat seperti token flag (bukan CSS/GraphQL/JSON):
/// alfanumerik dan `_ - + / = .` saja.
fn is_flag_body(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'/' | b'=' | b'.')
}

fn is_known_flag_prefix(lower: &str) -> bool {
    matches!(
        lower,
        "flag"
            | "ctf"
            | "htb"
            | "hackthebox"
            | "thm"
            | "tryhackme"
            | "picoctf"
            | "uiuctf"
            | "ductf"
            | "corctf"
            | "tjctf"
            | "lactf"
            | "amateursctf"
            | "dice"
            | "csawctf"
            | "utflag"
            | "irisctf"
            | "nitectf"
            | "b01lers"
            | "justctf"
            | "kalmarctf"
            | "sekaictf"
            | "crewctf"
            | "vsctf"
            | "maple"
            | "buckeye"
            | "ritsec"
            | "ictf"
            | "wctf"
            | "hxp"
            | "bsides"
            | "defcon"
            | "quals"
            | "tcp1p"
            | "nssctf"
            | "moectf"
    ) || lower.ends_with("ctf")
}

fn is_stoplist_prefix(lower: &str) -> bool {
    matches!(
        lower,
        "query"
            | "mutation"
            | "subscription"
            | "fragment"
            | "body"
            | "html"
            | "root"
            | "media"
            | "font"
            | "supports"
            | "keyframes"
            | "page"
            | "layer"
            | "scope"
            | "container"
            | "property"
            | "while"
            | "for"
            | "if"
            | "else"
            | "switch"
            | "match"
            | "select"
            | "function"
            | "class"
            | "namespace"
            | "interface"
            | "struct"
            | "enum"
            | "module"
            | "package"
            | "func"
            | "type"
            | "impl"
            | "trait"
            | "object"
            | "template"
            | "style"
            | "script"
            | "head"
            | "div"
            | "span"
            | "table"
            | "form"
            | "input"
            | "button"
            | "section"
            | "main"
            | "nav"
            | "header"
            | "footer"
            | "import"
            | "charset"
    )
}

struct FlagHit {
    value: String,
    prefix: String,
    offset: usize,
    confidence: &'static str,
}

fn find_flag_hits(data: &[u8], max: usize, raw: bool) -> Vec<FlagHit> {
    let mut out = Vec::new();
    if max == 0 {
        return out;
    }
    let mut i = 0usize;
    while i < data.len() {
        if data[i] != b'{' {
            i += 1;
            continue;
        }
        let mut start = i;
        while start > 0 && is_ident(data[start - 1]) && i - start < 25 {
            start -= 1;
        }
        let plen = i - start;
        let overlong = start > 0 && is_ident(data[start - 1]);
        if plen < 2 || plen > 24 || overlong {
            i += 1;
            continue;
        }
        let bstart = i + 1;
        let mut k = bstart;
        while k < data.len() && k - bstart < 128 && is_flag_body(data[k]) {
            k += 1;
        }
        let blen = k - bstart;
        if blen >= 4 && blen <= 128 && k < data.len() && data[k] == b'}' {
            let prefix = String::from_utf8_lossy(&data[start..i]).into_owned();
            let lower = prefix.to_ascii_lowercase();
            let confidence = if is_known_flag_prefix(&lower) {
                Some("high")
            } else if !raw && !is_stoplist_prefix(&lower) && blen >= 8 {
                Some("candidate")
            } else {
                None
            };
            if let Some(confidence) = confidence {
                let value = String::from_utf8_lossy(&data[start..=k]).into_owned();
                out.push(FlagHit {
                    value,
                    prefix,
                    offset: start,
                    confidence,
                });
                if out.len() >= max {
                    break;
                }
                i = k + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Cari token flag. Mengembalikan `(value, prefix, offset)` untuk kompatibilitas.
pub fn find_flags(data: &[u8], max: usize) -> Vec<(String, String, usize)> {
    find_flag_hits(data, max, false)
        .into_iter()
        .map(|h| (h.value, h.prefix, h.offset))
        .collect()
}

fn name_tokens(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_source_ext(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "c"
            | "h"
            | "hpp"
            | "hh"
            | "cc"
            | "cpp"
            | "cxx"
            | "go"
            | "py"
            | "pyi"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "java"
            | "kt"
            | "kts"
            | "rb"
            | "php"
            | "cs"
            | "swift"
            | "m"
            | "mm"
            | "scala"
            | "lua"
            | "pl"
            | "pm"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "vue"
            | "svelte"
    )
}

fn suspicious_reason(name: &str, path: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let p = path.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".bash_history"
            | ".zsh_history"
            | ".sh_history"
            | ".python_history"
            | ".mysql_history"
            | ".psql_history"
    ) || lower.ends_with("_history")
    {
        return Some("history");
    }
    if matches!(
        lower.as_str(),
        "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519" | "authorized_keys" | "known_hosts"
    ) || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".ppk")
        || p.contains("/.ssh/")
    {
        return Some("credential");
    }
    if lower.ends_with(".zip")
        || lower.ends_with(".tar")
        || lower.ends_with(".gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".bz2")
        || lower.ends_with(".xz")
        || lower.ends_with(".7z")
        || lower.ends_with(".rar")
    {
        return Some("archive");
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let source = is_source_ext(ext);
    let tokens = name_tokens(name);
    let has = |words: &[&str]| tokens.iter().any(|t| words.contains(&t.as_str()));
    if !source && has(&["flag", "ctf"]) {
        return Some("flag");
    }
    if !source && has(&["password", "passwords", "passwd", "passphrase"]) {
        return Some("password");
    }
    if !source && has(&["secret", "secrets"]) {
        return Some("secret");
    }
    if !source && has(&["credential", "credentials"]) {
        return Some("credential");
    }
    None
}

fn vol_label(vol: &VolumeRec) -> Option<String> {
    vol.label.clone().or_else(|| vol.name.clone())
}

struct FlagCollector {
    flags: Vec<FlagFinding>,
    index: HashMap<(i64, String), usize>,
}

impl FlagCollector {
    fn new() -> Self {
        Self {
            flags: Vec::new(),
            index: HashMap::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        value: &str,
        prefix: &str,
        confidence: &str,
        src: &SourceRec,
        vol: &VolumeRec,
        loc: FlagLocation,
    ) {
        let key = (vol.id, value.to_string());
        if let Some(&idx) = self.index.get(&key) {
            let f = &mut self.flags[idx];
            if f.confidence != "high" && confidence == "high" {
                f.confidence = "high".to_string();
            }
            // Lengkapi field utama dengan lokasi yang lebih informatif.
            if f.path.is_none() && loc.path.is_some() {
                f.path = loc.path.clone();
                f.node_id = loc.node_id;
                f.deleted = loc.deleted;
                if loc.kind == "content" {
                    f.in_file_offset = loc.in_file_offset;
                }
            }
            if f.offset.is_none() && loc.offset.is_some() {
                f.offset = loc.offset;
            }
            if f.in_file_offset.is_none() && loc.in_file_offset.is_some() {
                f.in_file_offset = loc.in_file_offset;
            }
            let dup = f.locations.iter().any(|l| {
                l.kind == loc.kind
                    && l.path == loc.path
                    && l.node_id == loc.node_id
                    && l.offset == loc.offset
                    && l.in_file_offset == loc.in_file_offset
            });
            if !dup && f.locations.len() < MAX_FLAG_LOCATIONS {
                f.locations.push(loc);
            }
            return;
        }
        if self.flags.len() >= MAX_FLAGS {
            return;
        }
        let path = loc.path.clone();
        let node_id = loc.node_id;
        let offset = loc.offset;
        let in_file_offset = loc.in_file_offset;
        let deleted = loc.deleted;
        self.flags.push(FlagFinding {
            value: value.to_string(),
            prefix: prefix.to_string(),
            confidence: confidence.to_string(),
            source_id: src.id,
            volume_id: vol.id,
            volume_label: vol_label(vol),
            path,
            node_id,
            deleted,
            offset,
            in_file_offset,
            locations: vec![loc],
        });
        self.index.insert(key, self.flags.len() - 1);
    }
}

fn add_file_flags(
    col: &mut FlagCollector,
    src: &SourceRec,
    vol: &VolumeRec,
    node: Option<&NodeRec>,
    kind: &str,
    data: &[u8],
) {
    for hit in find_flag_hits(data, MAX_FLAGS, false) {
        let loc = FlagLocation {
            kind: kind.to_string(),
            path: node.map(|n| n.path.clone()),
            node_id: node.map(|n| n.id),
            deleted: node.map(|n| n.deleted).unwrap_or(false),
            offset: None,
            in_file_offset: if kind == "content" {
                Some(hit.offset as u64)
            } else {
                None
            },
        };
        col.add(
            &hit.value,
            &hit.prefix,
            hit.confidence,
            src,
            vol,
            loc,
        );
    }
}

/// Baca head file dari satu volume logical (plain atau terdekripsi LUKS).
#[allow(clippy::too_many_arguments)]
fn scan_files_view(
    col: &mut FlagCollector,
    stats: &mut TriageStats,
    src: &SourceRec,
    vol: &VolumeRec,
    view: &View<'_>,
    nodes: &[NodeRec],
    notes: &mut Vec<String>,
    mismatch: &mut Vec<MismatchFinding>,
    encrypted: &mut Vec<EncryptedFinding>,
) {
    let candidates: Vec<&NodeRec> = nodes
        .iter()
        .filter(|n| n.kind == KIND_FILE && n.size > 0)
        .collect();
    if candidates.is_empty() {
        return;
    }
    let mut contents: HashMap<i64, Vec<u8>> = HashMap::new();
    match vol.fs_type.as_str() {
        "ext" => match Ext4::open(view.clone()) {
            Ok(fs) => {
                for n in &candidates {
                    let max = (n.size as usize).min(MAX_SCAN_FILE).max(1);
                    if let Ok(data) = fs.read_file_by_ino(n.inode as u32, max) {
                        contents.insert(n.id, data);
                    }
                }
            }
            Err(e) => notes.push(format!(
                "volume #{} ({}): failed to open ext: {e:#}",
                vol.id, vol.fs_type
            )),
        },
        "squashfs" => {
            let inos: HashSet<u32> = candidates.iter().map(|n| n.inode as u32).collect();
            match crate::squashfs::read_many(view, &inos, MAX_SCAN_FILE) {
                Ok(got) => {
                    for n in &candidates {
                        if let Some(data) = got.get(&(n.inode as u32)) {
                            contents.insert(n.id, data.clone());
                        }
                    }
                }
                Err(e) => notes.push(format!(
                    "volume #{} (squashfs): failed to read file: {e:#}",
                    vol.id
                )),
            }
        }
        "cpio" => {
            let offs: HashSet<i64> = candidates.iter().map(|n| n.inode).collect();
            match crate::cpio::read_many(view, &offs, MAX_SCAN_FILE) {
                Ok(got) => {
                    for n in &candidates {
                        if let Some(data) = got.get(&n.inode) {
                            contents.insert(n.id, data.clone());
                        }
                    }
                }
                Err(e) => notes.push(format!(
                    "volume #{} (cpio): failed to read file: {e:#}",
                    vol.id
                )),
            }
        }
        "ntfs" | "fat" | "exfat" => {
            let native: Result<HashMap<i64, Vec<u8>>> = match vol.fs_type.as_str() {
                "ntfs" => crate::ntfs::Ntfs::open(view.clone())
                    .map(|fs| {
                        let mut map = HashMap::new();
                        for n in &candidates {
                            let max = (n.size.max(0) as usize).min(MAX_SCAN_FILE).max(1);
                            if let Ok(data) = fs.read_file(n.inode, max) {
                                map.insert(n.id, data);
                            }
                        }
                        map
                    })
                    .map_err(anyhow::Error::from),
                "fat" => crate::fat::Fat::open(view.clone())
                    .map(|fs| {
                        let mut map = HashMap::new();
                        for n in &candidates {
                            let max = (n.size.max(0) as usize).min(MAX_SCAN_FILE).max(1);
                            if let Ok(data) = fs.read_file(n.inode, n.size.max(0) as u64, max) {
                                map.insert(n.id, data);
                            }
                        }
                        map
                    })
                    .map_err(anyhow::Error::from),
                _ => crate::exfat::Exfat::open(view.clone())
                    .map(|fs| {
                        let mut map = HashMap::new();
                        for n in &candidates {
                            let max = (n.size.max(0) as usize).min(MAX_SCAN_FILE).max(1);
                            if let Ok(data) = fs.read_file(n.inode, n.size.max(0) as u64, max) {
                                map.insert(n.id, data);
                            }
                        }
                        map
                    })
                    .map_err(anyhow::Error::from),
            };
            match native {
                Ok(map) => {
                    contents = map;
                }
                Err(e) => {
                    notes.push(format!(
                        "volume #{} ({}): native reader failed: {e:#}",
                        vol.id, vol.fs_type
                    ));
                    if vol.luks_meta().is_some() {
                        notes.push(format!(
                            "volume #{} ({}): fs {} inside LUKS is not supported by TSK (raw byte scan still runs)",
                            vol.id, vol.fs_type, vol.fs_type
                        ));
                    } else {
                        for n in &candidates {
                            let max = (n.size as usize).min(MAX_SCAN_FILE).max(1);
                            if let Ok(data) =
                                ops::icat_head(src.work(), vol.offset as u64 / 512, n.inode, max)
                            {
                                contents.insert(n.id, data);
                            }
                        }
                    }
                }
            }
        }
        other => {
            notes.push(format!(
                "volume #{}: fs `{other}` is not supported for file content scan (raw byte scan still runs)",
                vol.id
            ));
        }
    }

    for n in &candidates {
        let Some(data) = contents.get(&n.id) else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        stats.files_scanned += 1;
        stats.bytes_file_scanned += data.len() as u64;
        add_file_flags(col, src, vol, Some(n), "content", data);
        let head = &data[..data.len().min(64 * 1024)];
        let ti = crate::inspect::detect_type(&n.name, head);
        if let Some(reason) = crate::forensics::mismatch(&n.name, &ti) {
            if mismatch.len() < MAX_MISMATCH {
                mismatch.push(MismatchFinding {
                    path: n.path.clone(),
                    name: n.name.clone(),
                    node_id: n.id,
                    source_id: src.id,
                    volume_id: vol.id,
                    volume_label: vol_label(vol),
                    deleted: n.deleted,
                    size: n.size,
                    file_type: ti.file_type.clone(),
                    mime: ti.mime.clone(),
                    reason,
                });
            }
        }
        if let Some(reason) = crate::forensics::detect_encryption(&n.name, head) {
            if encrypted.len() < MAX_ENCRYPTED {
                encrypted.push(EncryptedFinding {
                    path: n.path.clone(),
                    name: n.name.clone(),
                    node_id: n.id,
                    source_id: src.id,
                    volume_id: vol.id,
                    volume_label: vol_label(vol),
                    deleted: n.deleted,
                    size: n.size,
                    reason,
                });
            }
        }
    }
}

fn scan_raw_view(
    col: &mut FlagCollector,
    stats: &mut TriageStats,
    src: &SourceRec,
    vol: &VolumeRec,
    view: &View<'_>,
    notes: &mut Vec<String>,
) {
    if view.size == 0 {
        return;
    }
    let mut buf = vec![0u8; RAW_CHUNK.min(view.size as usize)];
    let mut pos = 0u64;
    loop {
        let want = RAW_CHUNK.min((view.size - pos) as usize);
        if want == 0 {
            break;
        }
        if buf.len() < want {
            buf.resize(want, 0);
        }
        let mut got = 0usize;
        while got < want {
            match view.read_at(pos + got as u64, &mut buf[got..want]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) => {
                    notes.push(format!(
                        "volume #{}: byte scan failed at offset {}: {e}",
                        vol.id,
                        pos + got as u64
                    ));
                    break;
                }
            }
        }
        if got == 0 {
            break;
        }
        for hit in find_flag_hits(&buf[..got], MAX_FLAGS, true) {
            let loc = FlagLocation {
                kind: "raw".to_string(),
                path: None,
                node_id: None,
                deleted: false,
                offset: Some(pos + hit.offset as u64),
                in_file_offset: None,
            };
            col.add(
                &hit.value,
                &hit.prefix,
                hit.confidence,
                src,
                vol,
                loc,
            );
        }
        stats.bytes_raw_scanned += got as u64;
        let end = pos + got as u64;
        if end >= view.size {
            break;
        }
        let advance = (got as u64).saturating_sub(RAW_OVERLAP as u64);
        if advance == 0 {
            break;
        }
        pos += advance;
    }
}

/// Jalankan triage lintas source (opsional filter satu source).
pub fn run(db: &Db, opts: &TriageOpts) -> Result<TriageReport> {
    let t0 = Instant::now();
    let mut col = FlagCollector::new();
    let mut suspicious: Vec<NameFinding> = Vec::new();
    let mut mismatch: Vec<MismatchFinding> = Vec::new();
    let mut encrypted: Vec<EncryptedFinding> = Vec::new();
    let mut interesting: Vec<NameFinding> = Vec::new();
    let mut deleted: Vec<DeletedFinding> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut stats = TriageStats::default();
    let rules = opts
        .rules
        .clone()
        .unwrap_or_else(crate::forensics::builtin_rules);

    let sources = db.sources()?;
    for src in sources {
        if let Some(fid) = opts.source_id {
            if src.id != fid {
                continue;
            }
        }
        let vols = db.volumes(src.id)?;
        let img = match Image::open(&src.path) {
            Ok(i) => i,
            Err(e) => {
                notes.push(format!(
                    "source #{}: failed to open {}: {e:#}",
                    src.id, src.path
                ));
                for _ in &vols {
                    stats.volumes_skipped += 1;
                }
                continue;
            }
        };
        for vol in &vols {
            let label = vol_label(vol);
            // Node/nama/file: cukup sekali ambil dari DB.
            let nodes = db.nodes_for_volume(vol.id)?;

            for n in &nodes {
                // Flag di path/nama (termasuk direktori dan file terhapus).
                if !n.path.is_empty() {
                    add_file_flags(&mut col, &src, vol, Some(n), "filename", n.path.as_bytes());
                }
                if n.kind == KIND_FILE {
                    if let Some(reason) = suspicious_reason(&n.name, &n.path) {
                        if suspicious.len() < MAX_SUSPICIOUS {
                            suspicious.push(NameFinding {
                                path: n.path.clone(),
                                name: n.name.clone(),
                                node_id: n.id,
                                source_id: src.id,
                                volume_id: vol.id,
                                volume_label: label.clone(),
                                deleted: n.deleted,
                                size: n.size,
                                reason: reason.to_string(),
                            });
                        }
                    }
                    if n.deleted && deleted.len() < MAX_DELETED {
                        deleted.push(DeletedFinding {
                            path: n.path.clone(),
                            name: n.name.clone(),
                            node_id: n.id,
                            source_id: src.id,
                            volume_id: vol.id,
                            volume_label: label.clone(),
                            size: n.size,
                            mtime: n.mtime,
                            inode: n.inode,
                        });
                    }
                    if interesting.len() < MAX_INTERESTING {
                        if let Some(reason) =
                            crate::forensics::interesting_match(&n.name, &n.path, &rules)
                        {
                            interesting.push(NameFinding {
                                path: n.path.clone(),
                                name: n.name.clone(),
                                node_id: n.id,
                                source_id: src.id,
                                volume_id: vol.id,
                                volume_label: label.clone(),
                                deleted: n.deleted,
                                size: n.size,
                                reason,
                            });
                        }
                    }
                }
            }

            // Volume LUKS terkunci tidak punya node; lewati dengan catatan.
            if vol.fs_type == "luks" {
                notes.push(format!(
                    "source #{} volume #{}: LUKS locked, skipped (run unlock with a passphrase)",
                    src.id, vol.id
                ));
                stats.volumes_skipped += 1;
                continue;
            }

            let base_view = ops::open_view_from_records(&img, vol);
            let key: Option<Arc<CryptCtx>> = if vol.luks_meta().is_some() {
                if let Some(k) = opts.keys.get(&vol.id) {
                    Some(k.clone())
                } else if let Some(pass) = opts.passphrase.as_deref().filter(|p| !p.is_empty()) {
                    match luks::unlock(&base_view, pass) {
                        Ok(u) => Some(u.ctx),
                        Err(e) => {
                            notes.push(format!(
                                "source #{} volume #{}: LUKS unlock failed: {e:#}",
                                src.id, vol.id
                            ));
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if vol.luks_meta().is_some() && key.is_none() {
                notes.push(format!(
                    "source #{} volume #{}: LUKS locked, skipped (unlock/passphrase required)",
                    src.id, vol.id
                ));
                stats.volumes_skipped += 1;
                continue;
            }
            let view = match ops::open_view_with_key(&img, vol, key.as_ref()) {
                Ok(v) => v,
                Err(e) => {
                    notes.push(format!(
                        "source #{} volume #{}: failed to prepare view: {e:#}",
                        src.id, vol.id
                    ));
                    stats.volumes_skipped += 1;
                    continue;
                }
            };

            scan_files_view(
                &mut col,
                &mut stats,
                &src,
                vol,
                &view,
                &nodes,
                &mut notes,
                &mut mismatch,
                &mut encrypted,
            );
            if !opts.quick {
                scan_raw_view(&mut col, &mut stats, &src, vol, &view, &mut notes);
            }
            stats.volumes_scanned += 1;
        }
    }

    col.flags.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.value, &a.path).cmp(&(
            b.source_id,
            b.volume_id,
            &b.value,
            &b.path,
        ))
    });
    suspicious.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.path).cmp(&(b.source_id, b.volume_id, &b.path))
    });
    interesting.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.path).cmp(&(b.source_id, b.volume_id, &b.path))
    });
    mismatch.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.path).cmp(&(b.source_id, b.volume_id, &b.path))
    });
    encrypted.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.path).cmp(&(b.source_id, b.volume_id, &b.path))
    });
    deleted.sort_by(|a, b| {
        (a.source_id, a.volume_id, &a.path).cmp(&(b.source_id, b.volume_id, &b.path))
    });

    stats.elapsed_ms = t0.elapsed().as_millis() as u64;
    Ok(TriageReport {
        generated_at: now_secs(),
        quick: opts.quick,
        source_id: opts.source_id,
        flags: col.flags,
        suspicious,
        mismatch,
        encrypted,
        interesting,
        deleted,
        notes,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_flags_basic() {
        let data = b"hello flag{abc_123} and HTB{x} then CTF{1234} picoCTF{okay}";
        let hits = find_flags(data, 100);
        let vals: Vec<&str> = hits.iter().map(|h| h.0.as_str()).collect();
        assert_eq!(vals, vec!["flag{abc_123}", "CTF{1234}", "picoCTF{okay}"]);
        assert_eq!(hits[0].1, "flag");
        assert_eq!(hits[0].2, 6);
    }

    #[test]
    fn find_flags_rejects_long_or_short() {
        assert!(find_flags(b"flag{abc}", 10).is_empty());
        let long_prefix = format!("{}{{abcd}}", "a".repeat(30));
        assert!(find_flags(long_prefix.as_bytes(), 10).is_empty());
        assert!(find_flags(b"flag{abc def}", 10).is_empty());
        assert!(find_flags(b"a{abcd}", 10).is_empty());
    }

    #[test]
    fn find_flags_rejects_code_and_marks_candidates() {
        // CSS, GraphQL, JS-like code tidak boleh dianggap flag.
        assert!(find_flags(b"body{color:red;background:#fff}", 100).is_empty());
        assert!(find_flags(b"query{users{id}}", 100).is_empty());
        assert!(find_flags(b"mutation{deleteUser}", 100).is_empty());
        assert!(find_flags(b"fragment{UserFields}", 100).is_empty());
        // Prefix custom dengan body flag-like tetap muncul sebagai candidate.
        let hits = find_flag_hits(b"acme{deadbeef_1234}", 10, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].confidence, "candidate");
        let hits = find_flag_hits(b"flag{deadbeef_1234}", 10, false);
        assert_eq!(hits[0].confidence, "high");
        // Raw scan hanya menerima known prefix.
        assert!(find_flag_hits(b"acme{deadbeef_1234}", 10, true).is_empty());
        assert_eq!(find_flag_hits(b"HTB{deadbeef_1234}", 10, true).len(), 1);
    }

    #[test]
    fn suspicious_names_use_tokens_and_skip_source() {
        assert_eq!(suspicious_reason("flag.txt", "/flag.txt"), Some("flag"));
        assert_eq!(suspicious_reason("FLAG", "/FLAG"), Some("flag"));
        assert_eq!(suspicious_reason("flags.rs", "/src/flags.rs"), None);
        assert_eq!(suspicious_reason("flag.h", "/include/flag.h"), None);
        assert_eq!(suspicious_reason("flag-icon.css", "/web/flag-icon.css"), None);
        assert_eq!(suspicious_reason("libsecret.so", "/usr/lib/libsecret.so"), None);
        assert_eq!(suspicious_reason("password.txt", "/secret/password.txt"), Some("password"));
        assert_eq!(suspicious_reason("credentials.json", "/home/a/credentials.json"), Some("credential"));
        assert_eq!(suspicious_reason("id_rsa", "/home/a/.ssh/id_rsa"), Some("credential"));
    }
}
