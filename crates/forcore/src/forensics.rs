//! Aturan ringan M9: extension mismatch, deteksi enkripsi, dan interesting
//! file rules (bisa dikonfigurasi lewat file JSON opsional).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::inspect::TypeInfo;

fn ext_of(name: &str) -> String {
    name.rsplit('.')
        .next()
        .filter(|_| name.contains('.'))
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Ekstensi yang dianggap wajar untuk sebuah tipe konten (dari magic bytes).
fn expected_exts(ti: &TypeInfo) -> Option<&'static [&'static str]> {
    Some(match ti.mime.as_str() {
        "image/png" => &["png"],
        "image/jpeg" => &["jpg", "jpeg", "jpe", "jfif"],
        "image/gif" => &["gif"],
        "image/webp" => &["webp"],
        "image/bmp" => &["bmp", "dib"],
        "image/tiff" => &["tif", "tiff"],
        "image/svg+xml" => &["svg"],
        "application/pdf" => &["pdf"],
        "application/zip" => &[
            "zip", "jar", "apk", "epub", "odt", "ods", "odp", "xpi", "docx", "xlsx", "pptx",
            "kmz", "ipa",
        ],
        "application/gzip" => &["gz", "tgz", "tar.gz"],
        "application/x-xz" => &["xz", "txz"],
        "application/zstd" => &["zst", "tzst"],
        "application/x-7z-compressed" => &["7z"],
        "application/vnd.rar" => &["rar"],
        "application/x-tar" => &["tar"],
        "application/vnd.sqlite3" => &["sqlite", "sqlite3", "db", "db3", "s3db"],
        "application/x-ole-storage" => &[
            "doc", "xls", "ppt", "msi", "msg", "vsd", "pub", "mpp", "oft", "dot", "xlt", "pot",
        ],
        "application/x-executable" => &["so", "elf", "o", "bin", "ko", "axf"],
        "application/vnd.microsoft.portable-executable" => &["exe", "dll", "sys", "scr", "ocx", "cpl", "com"],
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => &["docx", "docm", "dotx", "dotm"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => &["xlsx", "xlsm", "xltx", "xltm"],
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => &["pptx", "pptm", "potx", "potm"],
        _ => return None,
    })
}

/// Bandingkan ekstensi vs tipe konten. Mengembalikan alasan mismatch atau
/// `None` bila cocok / tipe ambigu (teks, `.bin`, tanpa ekstensi, arsip
/// Office macro/OOXML, dsb.).
pub fn mismatch(name: &str, ti: &TypeInfo) -> Option<String> {
    let ext = ext_of(name);
    // Tipe ambigu / whitelist: jangan menandai false positive.
    if ext.is_empty()
        || matches!(ext.as_str(), "bin" | "dat" | "tmp" | "bak" | "old" | "part" | "download")
        || ti.category == "text"
        || ti.file_type == "Binary data"
    {
        return None;
    }
    let expected = expected_exts(ti)?;
    if expected.contains(&ext.as_str()) {
        return None;
    }
    // Office macro / dokumen OOXML yang di-rename: masih dalam keluarga zip.
    if ["docm", "xlsm", "pptm", "dotm", "xltm", "potm", "zip"].contains(&ext.as_str())
        && ti.category == "archive"
    {
        return None;
    }
    Some(format!(
        "extension .{ext} does not match content type ({} / {})",
        ti.file_type, ti.mime
    ))
}

/// Deteksi ringan file/container terenkripsi (tanpa cracking).
pub fn detect_encryption(name: &str, head: &[u8]) -> Option<String> {
    let starts = |sig: &[u8]| head.len() >= sig.len() && &head[..sig.len()] == sig;
    // ZIP local file header: general purpose bit flag bit 0 = encrypted.
    if starts(b"PK\x03\x04") && head.len() >= 8 {
        let flags = u16::from_le_bytes([head[6], head[7]]);
        if flags & 1 != 0 {
            return Some("ZIP archive entry is encrypted (password-protected)".into());
        }
    }
    // ZIP with encrypted central directory entries (bit 0 of flags at offset 8).
    if starts(b"PK\x01\x02") && head.len() >= 10 {
        let flags = u16::from_le_bytes([head[8], head[9]]);
        if flags & 1 != 0 {
            return Some("ZIP archive entry is encrypted (password-protected)".into());
        }
    }
    // PDF /Encrypt
    if starts(b"%PDF-") {
        let scan = &head[..head.len().min(1024 * 1024)];
        if scan.windows(8).any(|w| w == b"/Encrypt") {
            return Some("PDF document is encrypted (/Encrypt)".into());
        }
    }
    // OLE compound document with Office encryption streams.
    if starts(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        let has_utf16 = |needle: &str| -> bool {
            let bytes: Vec<u8> = needle
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect();
            head.windows(bytes.len()).any(|w| w == bytes.as_slice())
        };
        if has_utf16("EncryptedPackage") || has_utf16("EncryptionInfo") {
            return Some("Office document is encrypted (OLE EncryptedPackage)".into());
        }
    }
    // VeraCrypt / TrueCrypt volume header magic at offset 64.
    if head.len() >= 68 && (&head[64..68] == b"TRUE" || &head[64..68] == b"VERA") {
        return Some("VeraCrypt/TrueCrypt encrypted container header".into());
    }
    // LUKS header (already supported by unlock flow, label only here).
    if starts(b"LUKS\xba\xbe") {
        return Some("LUKS encrypted volume".into());
    }
    let _ = name;
    None
}

// ---------------- Interesting file rules ----------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InterestingRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub names: Vec<String>,
    /// Substring path patterns (case-insensitive).
    #[serde(default)]
    pub paths: Vec<String>,
}

pub fn builtin_rules() -> Vec<InterestingRule> {
    let r = |id: &str, reason: &str, extensions: &[&str], names: &[&str], paths: &[&str]| InterestingRule {
        id: id.to_string(),
        reason: reason.to_string(),
        extensions: extensions.iter().map(|s| s.to_string()).collect(),
        names: names.iter().map(|s| s.to_string()).collect(),
        paths: paths.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        r(
            "password-db",
            "interesting:password-database",
            &["kdbx", "kdb", "psafe3", "1pif", "opvault"],
            &["wallet.dat", "login.keychain-db"],
            &[],
        ),
        r(
            "env-config",
            "interesting:environment/config",
            &["env"],
            &[".env", ".netrc", ".htpasswd", ".npmrc", ".pypirc", ".gitconfig", "credentials"],
            &["/.aws/credentials", "/.docker/config.json"],
        ),
        r(
            "shell-script",
            "interesting:script",
            &["sh", "bash", "ps1", "bat", "cmd", "vbs"],
            &[],
            &[],
        ),
        r(
            "keystore",
            "interesting:crypto/keystore",
            &["jks", "keystore", "p12", "pfx", "ovpn"],
            &[],
            &[],
        ),
        r(
            "database",
            "interesting:database",
            &["sqlite", "sqlite3", "mdb", "accdb", "dbf"],
            &[],
            &[],
        ),
        r(
            "crypto-wallet-json",
            "interesting:wallet",
            &[],
            &["wallet.json", "keystore.json"],
            &[],
        ),
    ]
}

/// Muat rules bawaan + file JSON opsional (array `InterestingRule`).
pub fn load_rules(extra: Option<&Path>) -> Vec<InterestingRule> {
    let mut rules = builtin_rules();
    if let Some(p) = extra {
        if let Ok(raw) = std::fs::read_to_string(p) {
            if let Ok(mut more) = serde_json::from_str::<Vec<InterestingRule>>(&raw) {
                rules.append(&mut more);
            }
        }
    }
    rules
}

/// Kembalikan alasan rule interesting yang cocok untuk file ini.
pub fn interesting_match(name: &str, path: &str, rules: &[InterestingRule]) -> Option<String> {
    let n = name.to_ascii_lowercase();
    let p = path.to_ascii_lowercase();
    let ext = ext_of(name);
    for r in rules {
        if !ext.is_empty() && r.extensions.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext)) {
            return Some(reason_text(r));
        }
        if r.names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
            return Some(reason_text(r));
        }
        if r.paths.iter().any(|x| !x.is_empty() && p.contains(&x.to_ascii_lowercase())) {
            return Some(reason_text(r));
        }
    }
    None
}

fn reason_text(r: &InterestingRule) -> String {
    if r.reason.trim().is_empty() {
        format!("interesting:{}", r.id)
    } else {
        r.reason.clone()
    }
}
