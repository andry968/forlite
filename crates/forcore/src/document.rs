//! Basic OOXML document parsing (M7): docx text, xlsx sheets/tables, pptx
//! slide text. ZIP entries are parsed in memory; nothing is written.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::archive::{list_zip, zip_read_by_name};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slide {
    pub index: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum DocumentView {
    #[serde(rename = "docx")]
    Docx {
        paragraphs: Vec<String>,
        tables: usize,
        images: Vec<String>,
        truncated: bool,
    },
    #[serde(rename = "xlsx")]
    Xlsx { sheets: Vec<Sheet> },
    #[serde(rename = "pptx")]
    Pptx { slides: Vec<Slide> },
    #[serde(rename = "unsupported")]
    Unsupported { message: String },
}

const MAX_TEXT: usize = 1024 * 1024;

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Extract inner text of a tag (all occurrences) from an XML fragment.
fn tag_texts(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find(&open) {
        let start = pos + rel;
        // Must be followed by '>' or whitespace, not another name char.
        let after = xml.as_bytes().get(start + open.len()).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace()) {
            pos = start + open.len();
            continue;
        }
        let Some(gt_rel) = xml[start..].find('>') else {
            break;
        };
        let content_start = start + gt_rel + 1;
        if xml.as_bytes().get(start + gt_rel - 1) == Some(&b'/') {
            pos = content_start;
            continue;
        }
        let Some(close_rel) = xml[content_start..].find(&close) else {
            break;
        };
        out.push(unescape(&xml[content_start..content_start + close_rel]));
        pos = content_start + close_rel + close.len();
    }
    out
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr(tag: &str, key: &str) -> Option<String> {
    // Find `key="value"` in a start-tag string.
    let pat = format!("{key}=");
    let idx = tag.find(&pat)?;
    let rest = &tag[idx + pat.len()..];
    let q = rest.chars().next()?;
    if q != '"' && q != '\'' {
        return None;
    }
    let end = rest[1..].find(q)?;
    Some(unescape(&rest[1..1 + end]))
}

fn parse_docx(data: &[u8]) -> Result<DocumentView> {
    let Some(raw) = zip_read_by_name(data, "word/document.xml", 8 * 1024 * 1024)? else {
        bail!("word/document.xml not found");
    };
    let xml = String::from_utf8_lossy(&raw);
    let mut paragraphs = Vec::new();
    let mut truncated = false;
    let mut total = 0usize;
    let mut tables = 0usize;
    // Split paragraphs by <w:p ...> ... </w:p> so table cell paragraphs also appear.
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find("<w:p") {
        let start = pos + rel;
        let after = xml.as_bytes().get(start + 4).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace()) {
            pos = start + 4;
            continue;
        }
        let Some(gt_rel) = xml[start..].find('>') else {
            break;
        };
        let content_start = start + gt_rel + 1;
        let Some(end_rel) = xml[content_start..].find("</w:p>") else {
            break;
        };
        let inner = &xml[content_start..content_start + end_rel];
        let mut line = String::new();
        for t in tag_texts(inner, "w:t") {
            line.push_str(&t);
        }
        if line.contains('\t') {
            // keep tabs as-is
        }
        if inner.contains("<w:tab/>") && line.is_empty() {
            line.push('\t');
        }
        if !line.is_empty() {
            total += line.len();
            if paragraphs.len() >= 5000 || total > MAX_TEXT {
                truncated = true;
                break;
            }
            paragraphs.push(line);
        }
        pos = content_start + end_rel + 6;
    }
    // Count tables and list embedded media.
    let mut tpos = 0usize;
    while let Some(rel) = xml[tpos..].find("<w:tbl>") {
        tables += 1;
        tpos += rel + 7;
    }
    let mut images = Vec::new();
    if let Ok(entries) = list_zip(data, 2000) {
        for e in entries {
            if e.name.starts_with("word/media/") && !e.is_dir {
                images.push(e.name);
            }
        }
    }
    Ok(DocumentView::Docx {
        paragraphs,
        tables,
        images,
        truncated,
    })
}

fn parse_shared_strings(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(Some(raw)) = zip_read_by_name(data, "xl/sharedStrings.xml", 16 * 1024 * 1024) else {
        return out;
    };
    let xml = String::from_utf8_lossy(&raw);
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find("<si") {
        let start = pos + rel;
        let after = xml.as_bytes().get(start + 3).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace()) {
            pos = start + 3;
            continue;
        }
        let Some(gt_rel) = xml[start..].find('>') else {
            break;
        };
        let content_start = start + gt_rel + 1;
        let Some(end_rel) = xml[content_start..].find("</si>") else {
            break;
        };
        let inner = &xml[content_start..content_start + end_rel];
        let text = tag_texts(inner, "t").join("");
        out.push(text);
        if out.len() >= 100_000 {
            break;
        }
        pos = content_start + end_rel + 5;
    }
    out
}

fn col_index(cell_ref: &str) -> Option<usize> {
    let mut n = 0usize;
    let mut any = false;
    for c in cell_ref.chars() {
        if c.is_ascii_alphabetic() {
            any = true;
            n = n * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else {
            break;
        }
    }
    if any {
        Some(n - 1)
    } else {
        None
    }
}

fn parse_sheet(xml: &str, shared: &[String]) -> (Vec<Vec<String>>, bool) {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut truncated = false;
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find("<row") {
        let start = pos + rel;
        let after = xml.as_bytes().get(start + 4).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace()) {
            pos = start + 4;
            continue;
        }
        let Some(gt_rel) = xml[start..].find('>') else {
            break;
        };
        let content_start = start + gt_rel + 1;
        if xml.as_bytes().get(start + gt_rel - 1) == Some(&b'/') {
            pos = content_start;
            continue;
        }
        let Some(end_rel) = xml[content_start..].find("</row>") else {
            break;
        };
        let inner = &xml[content_start..content_start + end_rel];
        let mut cells: Vec<String> = Vec::new();
        let mut cpos = 0usize;
        while let Some(crel) = inner[cpos..].find("<c") {
            let cs = cpos + crel;
            let cafter = inner.as_bytes().get(cs + 2).copied().unwrap_or(b'>');
            if !(cafter == b'>' || cafter.is_ascii_whitespace() || cafter == b'/') {
                cpos = cs + 2;
                continue;
            }
            let Some(cgt) = inner[cs..].find('>') else {
                break;
            };
            let tag = &inner[cs..cs + cgt + 1];
            let self_close = tag.ends_with("/>");
            let ccontent_start = cs + cgt + 1;
            let (buf, next) = if self_close {
                (String::new(), ccontent_start)
            } else {
                match inner[ccontent_start..].find("</c>") {
                    Some(e) => (
                        inner[ccontent_start..ccontent_start + e].to_string(),
                        ccontent_start + e + 4,
                    ),
                    None => break,
                }
            };
            if cells.len() >= 100 {
                truncated = true;
                break;
            }
            let t = attr(tag, "t").unwrap_or_default();
            let val = if t == "inlineStr" {
                tag_texts(&buf, "t").join("")
            } else if t == "s" {
                let v = tag_texts(&buf, "v").join("");
                v.trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| shared.get(i).cloned())
                    .unwrap_or(v)
            } else {
                let v = tag_texts(&buf, "v").join("");
                if v.is_empty() {
                    tag_texts(&buf, "t").join("")
                } else {
                    unescape(&v)
                }
            };
            let col = attr(tag, "r")
                .and_then(|r| col_index(&r))
                .unwrap_or(cells.len());
            if col < 100 {
                if cells.len() <= col {
                    cells.resize(col + 1, String::new());
                }
                cells[col] = val;
            }
            cpos = next;
        }
        while cells.last().map(|s| s.is_empty()).unwrap_or(false) {
            cells.pop();
        }
        if rows.len() >= 500 {
            truncated = true;
            break;
        }
        rows.push(cells);
        pos = content_start + end_rel + 6;
    }
    (rows, truncated)
}

fn parse_xlsx(data: &[u8]) -> Result<DocumentView> {
    let shared = parse_shared_strings(data);
    let entries = list_zip(data, 2000)?;
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    // Map sheet names from workbook.xml + relationships.
    let mut rel_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let Ok(Some(raw)) = zip_read_by_name(data, "xl/_rels/workbook.xml.rels", 2 * 1024 * 1024) {
        let xml = String::from_utf8_lossy(&raw);
        let mut pos = 0usize;
        while let Some(rel) = xml[pos..].find("<Relationship") {
            let s = pos + rel;
            let Some(e) = xml[s..].find('>') else { break };
            let tag = &xml[s..s + e + 1];
            if let (Some(id), Some(target)) = (attr(tag, "Id"), attr(tag, "Target")) {
                let t = target.trim_start_matches('/').to_string();
                rel_map.insert(id, t);
            }
            pos = s + e + 1;
        }
    }
    let mut sheet_refs: Vec<(String, String)> = Vec::new();
    if let Ok(Some(raw)) = zip_read_by_name(data, "xl/workbook.xml", 4 * 1024 * 1024) {
        let xml = String::from_utf8_lossy(&raw);
        let mut pos = 0usize;
        while let Some(rel) = xml[pos..].find("<sheet") {
            let s = pos + rel;
            let after = xml.as_bytes().get(s + 6).copied().unwrap_or(b'>');
            if !(after == b'>' || after.is_ascii_whitespace() || after == b'/') {
                pos = s + 6;
                continue;
            }
            let Some(e) = xml[s..].find('>') else { break };
            let tag = &xml[s..s + e + 1];
            if let Some(name) = attr(tag, "name") {
                let target = attr(tag, "r:id")
                    .and_then(|id| rel_map.get(&id).cloned())
                    .or_else(|| {
                        attr(tag, "id")
                            .and_then(|id| rel_map.get(&id).cloned())
                    });
                if let Some(t) = target {
                    let path = if t.starts_with("xl/") {
                        t
                    } else {
                        format!("xl/{}", t.trim_start_matches('/'))
                    };
                    sheet_refs.push((name, path));
                }
            }
            pos = s + e + 1;
        }
    }
    if sheet_refs.is_empty() {
        let mut numbered: Vec<(usize, String)> = names
            .iter()
            .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
            .map(|n| {
                let num: usize = n
                    .trim_start_matches("xl/worksheets/sheet")
                    .trim_end_matches(".xml")
                    .parse()
                    .unwrap_or(0);
                (num, n.clone())
            })
            .collect();
        numbered.sort();
        for (i, (_, p)) in numbered.into_iter().enumerate() {
            sheet_refs.push((format!("Sheet{}", i + 1), p));
        }
    }
    let mut sheets = Vec::new();
    for (name, path) in sheet_refs.into_iter().take(10) {
        let Some(raw) = zip_read_by_name(data, &path, 16 * 1024 * 1024)? else {
            continue;
        };
        let xml = String::from_utf8_lossy(&raw);
        let (rows, truncated) = parse_sheet(&xml, &shared);
        sheets.push(Sheet {
            name: local_name(&name).to_string(),
            rows,
            truncated,
        });
        if sheets.len() >= 10 {
            break;
        }
    }
    Ok(DocumentView::Xlsx { sheets })
}

fn parse_pptx(data: &[u8]) -> Result<DocumentView> {
    let entries = list_zip(data, 2000)?;
    let mut slides: Vec<(usize, String)> = Vec::new();
    for e in &entries {
        if e.name.starts_with("ppt/slides/slide") && e.name.ends_with(".xml") {
            let num: usize = e
                .name
                .trim_start_matches("ppt/slides/slide")
                .trim_end_matches(".xml")
                .parse()
                .unwrap_or(0);
            slides.push((num, e.name.clone()));
        }
    }
    slides.sort_by_key(|(n, _)| *n);
    let mut out = Vec::new();
    for (num, slide_name) in slides.into_iter().take(500) {
        let Some(raw) = zip_read_by_name(data, &slide_name, 8 * 1024 * 1024)? else {
            continue;
        };
        let xml = String::from_utf8_lossy(&raw);
        let mut text = String::new();
        // Each <a:p> is a line; runs <a:t> are text.
        let mut pos = 0usize;
        while let Some(rel) = xml[pos..].find("<a:p") {
            let s = pos + rel;
            let after = xml.as_bytes().get(s + 4).copied().unwrap_or(b'>');
            if !(after == b'>' || after.is_ascii_whitespace()) {
                pos = s + 4;
                continue;
            }
            let Some(e) = xml[s..].find("</a:p>") else {
                break;
            };
            let inner = &xml[s..s + e];
            let line = tag_texts(inner, "a:t").join("");
            if !line.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&line);
            }
            pos = s + e + 5;
        }
        if text.len() > MAX_TEXT {
            text.truncate(MAX_TEXT);
            text.push('…');
        }
        out.push(Slide {
            index: num,
            text,
        });
    }
    Ok(DocumentView::Pptx { slides: out })
}

/// Parse a document from its raw bytes. Returns `Unsupported` for legacy
/// Office formats instead of failing.
pub fn parse_document(name: &str, bytes: &[u8]) -> DocumentView {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    if bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") || matches!(ext, "doc" | "xls" | "ppt") {
        return DocumentView::Unsupported {
            message: "Legacy binary Office documents (.doc/.xls/.ppt) are not supported. Use Text/Hex/Metadata or download the file.".into(),
        };
    }
    if !crate::archive::is_zip(bytes) {
        return DocumentView::Unsupported {
            message: "This file is not an OOXML document.".into(),
        };
    }
    let res = if ext == "xlsx" || has_member(bytes, "xl/workbook.xml") {
        parse_xlsx(bytes)
    } else if ext == "pptx" || has_member(bytes, "ppt/presentation.xml") {
        parse_pptx(bytes)
    } else {
        parse_docx(bytes)
    };
    match res {
        Ok(d) => d,
        Err(e) => DocumentView::Unsupported {
            message: format!("Cannot parse document: {e:#}"),
        },
    }
}

fn has_member(data: &[u8], name: &str) -> bool {
    list_zip(data, 2000)
        .map(|es| es.iter().any(|e| e.name == name))
        .unwrap_or(false)
}

// Re-export helper so server can read OOXML metadata consistently.
pub fn document_is_supported(_name: &str, bytes: &[u8]) -> bool {
    crate::archive::is_zip(bytes)
}
