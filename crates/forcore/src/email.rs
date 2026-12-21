//! Email artifacts (M9): parser native EML/MBOX berbatas (header + multipart
//! teks/html + lampiran) dan daftar pesan lintas file di dalam case.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::db::{Db, KIND_FILE};
use crate::image::Image;
use crate::luks::CryptCtx;
use crate::ops;

pub const MAX_MESSAGES_PER_FILE: usize = 500;
pub const MAX_EMAIL_FILES: usize = 500;
pub const MAX_TOTAL_MESSAGES: usize = 5000;
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_BODY_TEXT: usize = 200 * 1024;
pub const MAX_ATTACHMENT_PREVIEW: usize = 64 * 1024;
const MAX_DEPTH: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EmailAttachment {
    pub name: String,
    pub mime: String,
    pub size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ParsedEmail {
    pub index: usize,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub body_text: String,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub attachments: Vec<EmailAttachment>,
    #[serde(default)]
    pub raw_size: usize,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailSummary {
    pub node_id: i64,
    pub volume_id: i64,
    pub source_id: i64,
    pub path: String,
    pub name: String,
    pub index: usize,
    pub date: String,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub attachments: Vec<String>,
    pub size: i64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EmailScan {
    pub messages: Vec<EmailSummary>,
    pub files_scanned: usize,
    pub notes: Vec<String>,
    pub truncated: bool,
}

fn decode_base64_lenient(s: &str) -> Vec<u8> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.trim_end_matches('='))
        })
        .unwrap_or_default()
}

fn decode_qp(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'=' {
            if i + 2 < s.len() && s[i + 1] == b'\r' && s[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < s.len() && s[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < s.len() {
                let hi = (s[i + 1] as char).to_digit(16);
                let lo = (s[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

fn bytes_to_string(charset: &str, data: &[u8]) -> String {
    let cs = charset.to_ascii_lowercase();
    if cs.contains("utf-16") || cs.contains("utf16") {
        let le = !cs.contains("be");
        let units: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if cs.contains("iso-8859-1") || cs.contains("latin") || cs.contains("windows-1252") {
        return data.iter().map(|&b| b as char).collect();
    }
    String::from_utf8_lossy(data).to_string()
}

fn decode_header_value(v: &str) -> String {
    let unfolded = v.replace("\r\n", "").replace('\n', " ");
    let unfolded = unfolded.trim().to_string();
    if !unfolded.contains("=?") {
        return unfolded;
    }
    let mut out = String::new();
    let bytes = unfolded.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'=' && bytes[i + 1] == b'?' {
            if let Some(rest) = unfolded[i + 2..].find("?=") {
                let word = &unfolded[i + 2..i + 2 + rest];
                let parts: Vec<&str> = word.splitn(3, '?').collect();
                if parts.len() == 3 {
                    let charset = parts[0];
                    let enc = parts[1].to_ascii_uppercase();
                    let text = parts[2];
                    let decoded = match enc.as_str() {
                        "B" => {
                            let raw = decode_base64_lenient(text);
                            bytes_to_string(charset, &raw)
                        }
                        "Q" => {
                            let replaced = text.replace('_', " ");
                            let raw = decode_qp(replaced.as_bytes());
                            bytes_to_string(charset, &raw)
                        }
                        _ => text.to_string(),
                    };
                    out.push_str(&decoded);
                    i = i + 2 + rest + 2;
                    // Whitespace between adjacent encoded-words is ignored.
                    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                        if unfolded[i..].starts_with(" =?") {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        let ch = unfolded[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

struct Headers {
    map: HashMap<String, String>,
}

impl Headers {
    fn get(&self, k: &str) -> Option<&str> {
        self.map.get(&k.to_ascii_lowercase()).map(|s| s.as_str())
    }
}

fn split_headers_body(raw: &[u8]) -> (Headers, &[u8]) {
    // Cari blank line pertama (\r\n\r\n atau \n\n).
    let mut head_end = raw.len();
    let mut body_start = raw.len();
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i] == b'\n' {
            if i + 1 < raw.len() && raw[i + 1] == b'\n' {
                head_end = i;
                body_start = i + 2;
                break;
            }
            if i + 2 < raw.len() && raw[i + 1] == b'\r' && raw[i + 2] == b'\n' {
                head_end = i;
                body_start = i + 3;
                break;
            }
        }
        i += 1;
    }

    let head = String::from_utf8_lossy(&raw[..head_end]);
    let mut map: HashMap<String, String> = HashMap::new();
    let mut last_key: Option<String> = None;
    for line in head.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(k) = &last_key {
                if let Some(v) = map.get_mut(k) {
                    v.push(' ');
                    v.push_str(line.trim());
                }
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            map.insert(key.clone(), v.trim().to_string());
            last_key = Some(key);
        } else {
            last_key = None;
        }
    }
    (Headers { map }, &raw[body_start.min(raw.len())..])
}

fn param_value(header: &str, key: &str) -> Option<String> {
    for part in header.split(';').skip(1) {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                let v = v.trim().trim_matches('"').to_string();
                return Some(decode_header_value(&v));
            }
        }
    }
    None
}

fn header_media_type(header: &str) -> String {
    header
        .split(';')
        .next()
        .unwrap_or("text/plain")
        .trim()
        .to_ascii_lowercase()
}

fn decode_body(raw: &[u8], cte: &str, _charset: &str) -> Vec<u8> {
    match cte.trim().to_ascii_lowercase().as_str() {
        "base64" => {
            let s = String::from_utf8_lossy(raw);
            decode_base64_lenient(&s)
        }
        "quoted-printable" => decode_qp(raw),
        _ => raw.to_vec(),
    }
}

fn looks_textual(data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    let head = &data[..data.len().min(4096)];
    if head.contains(&0) {
        return false;
    }
    let printable = head
        .iter()
        .filter(|&&c| c == b'\n' || c == b'\r' || c == b'\t' || (0x20..0x7f).contains(&c))
        .count();
    printable * 100 / head.len() >= 85
}

fn split_multipart<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delim = format!("--{boundary}");
    let dbytes = delim.as_bytes();
    let mut positions: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i + dbytes.len() <= body.len() {
        if &body[i..i + dbytes.len()] == dbytes {
            let at_line_start = i == 0 || body[i - 1] == b'\n';
            if at_line_start {
                positions.push(i);
                i += dbytes.len();
                continue;
            }
        }
        i += 1;
    }
    let mut parts = Vec::new();
    for w in positions.windows(2) {
        let start = w[0] + dbytes.len();
        // Skip to end of delimiter line.
        let mut s = start;
        while s < body.len() && body[s] != b'\n' {
            s += 1;
        }
        if s < body.len() {
            s += 1;
        }
        let mut e = w[1];
        // Trim trailing CR/LF before next boundary.
        while e > s && (body[e - 1] == b'\n' || body[e - 1] == b'\r') {
            e -= 1;
        }
        if s <= e {
            parts.push(&body[s..e]);
        }
    }
    parts
}

fn parse_entity(
    raw: &[u8],
    depth: usize,
    out_text: &mut String,
    out_html: &mut String,
    attachments: &mut Vec<EmailAttachment>,
    truncated: &mut bool,
) {
    if depth > MAX_DEPTH {
        *truncated = true;
        return;
    }
    let (hdrs, body) = split_headers_body(raw);
    let ct = hdrs.get("content-type").unwrap_or("text/plain");
    let media = header_media_type(ct);
    let cte = hdrs.get("content-transfer-encoding").unwrap_or("");
    let charset = param_value(ct, "charset").unwrap_or_else(|| "utf-8".into());
    let disp = hdrs.get("content-disposition").unwrap_or("");
    let filename = param_value(disp, "filename").or_else(|| param_value(ct, "name"));
    let disp_type = header_media_type(disp);

    if media.starts_with("multipart/") {
        if let Some(boundary) = param_value(ct, "boundary") {
            for part in split_multipart(body, &boundary) {
                parse_entity(part, depth + 1, out_text, out_html, attachments, truncated);
            }
        } else {
            *truncated = true;
        }
        return;
    }

    let decoded = decode_body(body, cte, &charset);
    if disp_type == "attachment" || filename.is_some() || (!media.starts_with("text/") && !media.starts_with("multipart/")) {
        let name = filename.unwrap_or_else(|| format!("attachment-{}", attachments.len() + 1));
        let preview = if looks_textual(&decoded) {
            let s = bytes_to_string(&charset, &decoded[..decoded.len().min(MAX_ATTACHMENT_PREVIEW)]);
            Some(s)
        } else {
            None
        };
        attachments.push(EmailAttachment {
            name,
            mime: media,
            size: decoded.len(),
            preview_text: preview,
        });
        return;
    }

    if media == "text/html" {
        if out_html.len() < MAX_BODY_TEXT {
            let s = bytes_to_string(&charset, &decoded);
            let room = MAX_BODY_TEXT - out_html.len();
            out_html.push_str(&s.chars().take(room).collect::<String>());
        } else {
            *truncated = true;
        }
    } else if out_text.len() < MAX_BODY_TEXT {
        let s = bytes_to_string(&charset, &decoded);
        let room = MAX_BODY_TEXT - out_text.len();
        out_text.push_str(&s.chars().take(room).collect::<String>());
    } else {
        *truncated = true;
    }
}

/// Parse satu pesan email (raw bytes) menjadi `ParsedEmail`.
pub fn parse_message(raw: &[u8], index: usize) -> ParsedEmail {
    let (hdrs, _) = split_headers_body(raw);
    let get = |k: &str| -> String {
        hdrs.get(k).map(decode_header_value).unwrap_or_default()
    };
    let mut body_text = String::new();
    let mut body_html = String::new();
    let mut attachments = Vec::new();
    let mut truncated = raw.len() > MAX_MESSAGE_BYTES;
    let slice = &raw[..raw.len().min(MAX_MESSAGE_BYTES)];
    parse_entity(slice, 0, &mut body_text, &mut body_html, &mut attachments, &mut truncated);
    ParsedEmail {
        index,
        date: get("date"),
        from: get("from"),
        to: get("to"),
        cc: get("cc"),
        subject: get("subject"),
        message_id: get("message-id"),
        body_text,
        body_html,
        attachments,
        raw_size: raw.len(),
        truncated,
    }
}

/// Parse file `.eml` (satu pesan).
pub fn parse_eml(raw: &[u8]) -> Vec<ParsedEmail> {
    vec![parse_message(raw, 0)]
}

/// Pecah MBOX menjadi pesan-pesan lalu parse tiap pesan (dengan limit).
pub fn parse_mbox(raw: &[u8]) -> Vec<ParsedEmail> {
    let mut starts: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let at_start = i == 0 || raw[i - 1] == b'\n';
        if at_start && raw[i..].starts_with(b"From ") {
            let line_end = raw[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|p| i + p)
                .unwrap_or(raw.len());
            let line = &raw[i..line_end];
            // Delimiter MBOX biasanya berisi tanggal; abaikan baris "From: " header.
            if line.len() > 5 && !line.starts_with(b"From:") {
                starts.push(i);
            }
        }
        match raw[i..].iter().position(|&b| b == b'\n') {
            Some(p) => i = i + p + 1,
            None => break,
        }
    }
    if starts.is_empty() {
        if raw.is_empty() {
            return Vec::new();
        }
        return vec![parse_message(raw, 0)];
    }
    let mut out = Vec::new();
    for (idx, &start) in starts.iter().enumerate() {
        if idx >= MAX_MESSAGES_PER_FILE {
            break;
        }
        let mut s = start;
        while s < raw.len() && raw[s] != b'\n' {
            s += 1;
        }
        if s < raw.len() {
            s += 1;
        }
        let e = starts.get(idx + 1).copied().unwrap_or(raw.len());
        if s < e {
            out.push(parse_message(&raw[s..e], idx));
        }
    }
    out
}

/// Apakah nama file cocok kandidat email?
pub fn is_email_candidate(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    if l.ends_with(".eml") || l.ends_with(".mbox") || l.ends_with(".mbx") || l.ends_with(".olm") {
        return true;
    }
    matches!(l.as_str(), "inbox" | "sent" | "drafts" | "outbox" | "mbox")
}

/// Parse file kandidat email menjadi daftar pesan (EML atau MBOX).
pub fn parse_email_file(name: &str, raw: &[u8]) -> Vec<ParsedEmail> {
    let l = name.to_ascii_lowercase();
    if l.ends_with(".eml") {
        return parse_eml(raw);
    }
    parse_mbox(raw)
}

/// Scan semua file email di case dan kembalikan daftar ringkas lintas file.
pub fn scan_case(
    db: &Db,
    keys: &HashMap<i64, Arc<CryptCtx>>,
) -> Result<EmailScan> {
    let mut out = EmailScan::default();
    'outer: for src in db.sources()? {
        let img = match Image::open(&src.path) {
            Ok(i) => i,
            Err(e) => {
                out.notes.push(format!("source #{}: cannot open: {e:#}", src.id));
                continue;
            }
        };
        for vol in db.volumes(src.id)? {
            if vol.fs_type == "luks" {
                continue;
            }
            let key = keys.get(&vol.id).cloned();
            if vol.luks_meta().is_some() && key.is_none() {
                continue;
            }
            let view = match ops::open_view_with_key(&img, &vol, key.as_ref()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let nodes = db.nodes_for_volume(vol.id)?;
            for n in nodes {
                if n.kind != KIND_FILE || !is_email_candidate(&n.name) {
                    continue;
                }
                if out.files_scanned >= MAX_EMAIL_FILES || out.messages.len() >= MAX_TOTAL_MESSAGES {
                    out.truncated = true;
                    break 'outer;
                }
                let want = (n.size.max(0) as usize).min(MAX_MESSAGE_BYTES).max(1);
                let data = match ops::read_node_with_view(&view, &src, &vol, &n, want) {
                    Ok(d) => d,
                    Err(e) => {
                        out.notes.push(format!("{}: read failed: {e:#}", n.path));
                        continue;
                    }
                };
                let msgs = parse_email_file(&n.name, &data);
                if msgs.is_empty() {
                    continue;
                }
                out.files_scanned += 1;
                for m in msgs {
                    if out.messages.len() >= MAX_TOTAL_MESSAGES {
                        out.truncated = true;
                        break;
                    }
                    out.messages.push(EmailSummary {
                        node_id: n.id,
                        volume_id: vol.id,
                        source_id: src.id,
                        path: n.path.clone(),
                        name: n.name.clone(),
                        index: m.index,
                        date: m.date,
                        from: m.from,
                        to: m.to,
                        subject: m.subject,
                        attachments: m.attachments.iter().map(|a| a.name.clone()).collect(),
                        size: n.size,
                        truncated: m.truncated,
                    });
                }
            }
        }
    }
    out.messages.sort_by(|a, b| {
        (a.source_id, a.volume_id, a.path.as_str(), a.index)
            .cmp(&(b.source_id, b.volume_id, b.path.as_str(), b.index))
    });
    Ok(out)
}
