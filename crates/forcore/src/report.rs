//! Laporan case: gabungkan ringkasan DB + hasil triage menjadi Markdown,
//! HTML mandiri, atau JSON.

use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db, SCHEMA_VERSION};
use crate::luks::LuksMeta;
use crate::triage::TriageReport;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReportStats {
    pub total: i64,
    pub dirs: i64,
    pub files: i64,
    pub deleted: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportVolume {
    pub id: i64,
    pub idx: i64,
    pub fs_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    pub offset: i64,
    pub length: i64,
    pub stats: ReportStats,
    /// Metadata header LUKS non-rahasia kalau volume adalah container LUKS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub luks: Option<LuksMeta>,
    /// `terbuka`, `terkunci`, atau `-`.
    pub luks_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportSource {
    pub id: i64,
    pub path: String,
    pub format: String,
    pub size: i64,
    pub state: String,
    pub volumes: Vec<ReportVolume>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReportTotals {
    pub sources: usize,
    pub volumes: usize,
    pub nodes: i64,
    pub dirs: i64,
    pub files: i64,
    pub deleted: i64,
    pub bytes: i64,
    pub flags: usize,
    pub suspicious: usize,
    pub deleted_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportTag {
    pub label: String,
    pub path: String,
    pub name: String,
    pub source_id: i64,
    pub volume_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReportTimeline {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_mtime: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mtime: Option<i64>,
    pub dated_files: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseReport {
    pub title: String,
    pub generated_at: i64,
    pub case_path: String,
    pub schema_version: i64,
    pub sources: Vec<ReportSource>,
    pub totals: ReportTotals,
    pub tags: Vec<ReportTag>,
    pub timeline: ReportTimeline,
    pub triage: TriageReport,
}

/// Kumpulkan data laporan dari DB + hasil triage yang sudah dijalankan.
pub fn build(db: &Db, triage: TriageReport, case_path: &Path) -> Result<CaseReport> {
    let mut sources = Vec::new();
    let mut totals = ReportTotals::default();
    for s in db.sources()? {
        let mut volumes = Vec::new();
        for v in db.volumes(s.id)? {
            let st = db.stats(v.id)?;
            totals.nodes += st.total;
            totals.dirs += st.dirs;
            totals.files += st.files;
            totals.deleted += st.deleted;
            totals.bytes += st.bytes;
            let luks = v.luks_meta();
            let luks_status = match (&luks, v.fs_type.as_str()) {
                (Some(_), "luks") => "terkunci".to_string(),
                (Some(_), _) => "terbuka".to_string(),
                (None, _) => "-".to_string(),
            };
            volumes.push(ReportVolume {
                id: v.id,
                idx: v.idx,
                fs_type: v.fs_type.clone(),
                label: v.label.clone(),
                name: v.name.clone(),
                uuid: v.uuid.clone(),
                offset: v.offset,
                length: v.length,
                stats: ReportStats {
                    total: st.total,
                    dirs: st.dirs,
                    files: st.files,
                    deleted: st.deleted,
                    bytes: st.bytes,
                },
                luks,
                luks_status,
            });
            totals.volumes += 1;
        }
        sources.push(ReportSource {
            id: s.id,
            path: s.path,
            format: s.format,
            size: s.size,
            state: s.state,
            volumes,
        });
        totals.sources += 1;
    }

    let tags = db
        .all_tags()?
        .into_iter()
        .map(|t| ReportTag {
            label: t.label,
            path: t.path,
            name: t.name,
            source_id: t.source_id,
            volume_id: t.volume_id,
            deleted: t.deleted,
        })
        .collect();
    let (min_mtime, max_mtime, dated_files) = db.timeline_range()?;
    totals.flags = triage.flags.len();
    totals.suspicious = triage.suspicious.len();
    totals.deleted_files = triage.deleted.len();

    Ok(CaseReport {
        title: "Laporan Case forlite".to_string(),
        generated_at: now_secs(),
        case_path: case_path.display().to_string(),
        schema_version: SCHEMA_VERSION,
        sources,
        totals,
        tags,
        timeline: ReportTimeline {
            min_mtime,
            max_mtime,
            dated_files,
        },
        triage,
    })
}

fn fmt_ts(ts: i64) -> String {
    if ts <= 0 {
        return "-".into();
    }
    let days = ts.div_euclid(86400);
    let rem = ts.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn human_size(n: i64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn escape_md(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn flag_locations_text(f: &crate::triage::FlagFinding) -> String {
    let mut parts = Vec::new();
    for l in &f.locations {
        let mut s = l.kind.clone();
        if let Some(p) = &l.path {
            s.push(' ');
            s.push_str(&format!("src{}:{}", f.source_id, p));
            if l.deleted {
                s.push_str(" [deleted]");
            }
        }
        if let Some(o) = l.offset {
            s.push_str(&format!(" offset=0x{o:x}"));
        }
        if let Some(o) = l.in_file_offset {
            s.push_str(&format!(" file_offset=0x{o:x}"));
        }
        parts.push(s);
    }
    parts.join("; ")
}

/// Render laporan ke Markdown.
pub fn render_markdown(r: &CaseReport) -> String {
    let mut o = String::new();
    o.push_str("# Laporan Case forlite\n\n");
    o.push_str(&format!("- Dibuat: {}\n", fmt_ts(r.generated_at)));
    o.push_str(&format!("- Case: `{}`\n", r.case_path));
    o.push_str(&format!("- Schema DB: v{}\n\n", r.schema_version));

    o.push_str("## Ringkasan\n\n");
    o.push_str("| Source | Volume | Entry | File | Dir | Terhapus | Ukuran |\n");
    o.push_str("|---:|---:|---:|---:|---:|---:|---:|\n");
    o.push_str(&format!(
        "| {} | {} | {} | {} | {} | {} | {} |\n\n",
        r.totals.sources,
        r.totals.volumes,
        r.totals.nodes,
        r.totals.files,
        r.totals.dirs,
        r.totals.deleted,
        human_size(r.totals.bytes)
    ));
    o.push_str(&format!(
        "- Flag triage: **{}**, temuan nama mencurigakan: **{}**, file terhapus (triage): **{}**\n",
        r.totals.flags, r.totals.suspicious, r.totals.deleted_files
    ));
    o.push_str(&format!(
        "- Timeline: {} s/d {} ({} file bertanggal)\n\n",
        r.timeline
            .min_mtime
            .map(fmt_ts)
            .unwrap_or_else(|| "-".into()),
        r.timeline
            .max_mtime
            .map(fmt_ts)
            .unwrap_or_else(|| "-".into()),
        r.timeline.dated_files
    ));

    o.push_str("## Source & Volume\n\n");
    if r.sources.is_empty() {
        o.push_str("(tidak ada source)\n\n");
    }
    for s in &r.sources {
        o.push_str(&format!(
            "### Source #{} — `{}`\n\n",
            s.id,
            escape_md(&s.path)
        ));
        o.push_str(&format!(
            "Format: **{}**, ukuran: {}, state: `{}`\n\n",
            s.format,
            human_size(s.size),
            s.state
        ));
        if s.volumes.is_empty() {
            o.push_str("(tidak ada volume)\n\n");
            continue;
        }
        o.push_str("| # | FS | Label | Offset | Ukuran | Entry | File | Dir | Terhapus | LUKS |\n");
        o.push_str("|---:|---|---|---:|---:|---:|---:|---:|---:|---|\n");
        for v in &s.volumes {
            let luks = match &v.luks {
                Some(m) => format!(
                    "LUKS{} {} {}/{} ({})",
                    m.version, m.cipher, m.mode, m.key_size, v.luks_status
                ),
                None => "-".to_string(),
            };
            o.push_str(&format!(
                "| {} | {} | {} | 0x{:x} | {} | {} | {} | {} | {} | {} |\n",
                v.idx,
                v.fs_type,
                escape_md(v.label.as_deref().or(v.name.as_deref()).unwrap_or("-")),
                v.offset,
                human_size(v.length),
                v.stats.total,
                v.stats.files,
                v.stats.dirs,
                v.stats.deleted,
                escape_md(&luks)
            ));
        }
        o.push('\n');
    }

    o.push_str("## Tag\n\n");
    if r.tags.is_empty() {
        o.push_str("(belum ada tag)\n\n");
    } else {
        o.push_str("| Label | Path | Source | Terhapus |\n|---|---|---:|---|\n");
        for t in &r.tags {
            o.push_str(&format!(
                "| {} | `src{}:{}` | {} | {} |\n",
                escape_md(&t.label),
                t.source_id,
                escape_md(&t.path),
                t.source_id,
                if t.deleted { "ya" } else { "tidak" }
            ));
        }
        o.push('\n');
    }

    o.push_str("## Triage CTF\n\n");
    let st = &r.triage.stats;
    o.push_str(&format!(
        "- Mode: {}, waktu: {} ms\n- Volume dipindai: {}, dilewati: {}\n- File dipindai: {} ({} byte), byte volume dipindai: {}\n\n",
        if r.triage.quick { "quick (tanpa scan byte)" } else { "lengkap" },
        st.elapsed_ms,
        st.volumes_scanned,
        st.volumes_skipped,
        st.files_scanned,
        st.bytes_file_scanned,
        st.bytes_raw_scanned
    ));

    o.push_str(&format!("### Flag ({})\n\n", r.triage.flags.len()));
    if r.triage.flags.is_empty() {
        o.push_str("(tidak ada flag ditemukan)\n\n");
    } else {
        o.push_str("```text\n");
        for f in &r.triage.flags {
            o.push_str(&format!("{}\n", f.value));
        }
        o.push_str("```\n\n");
        o.push_str("| Flag | Lokasi |\n|---|---|\n");
        for f in &r.triage.flags {
            let loc = flag_locations_text(f);
            o.push_str(&format!(
                "| `{}` | {} |\n",
                escape_md(&f.value),
                escape_md(&loc)
            ));
        }
        o.push('\n');
    }

    o.push_str(&format!(
        "### Temuan lain ({})\n\n",
        r.triage.suspicious.len()
    ));
    if r.triage.suspicious.is_empty() {
        o.push_str("(tidak ada nama mencurigakan)\n\n");
    } else {
        o.push_str("| Path | Alasan | Source | Ukuran | Terhapus |\n|---|---|---:|---:|---|\n");
        for n in &r.triage.suspicious {
            o.push_str(&format!(
                "| `src{}:{}` | {} | {} | {} | {} |\n",
                n.source_id,
                escape_md(&n.path),
                n.reason,
                n.source_id,
                human_size(n.size),
                if n.deleted { "ya" } else { "tidak" }
            ));
        }
        o.push('\n');
    }

    o.push_str(&format!(
        "### File terhapus ({})\n\n",
        r.triage.deleted.len()
    ));
    if r.triage.deleted.is_empty() {
        o.push_str("(tidak ada file terhapus)\n\n");
    } else {
        o.push_str("| Path | Source | Ukuran | mtime |\n|---|---:|---:|---|\n");
        for d in &r.triage.deleted {
            o.push_str(&format!(
                "| `src{}:{}` | {} | {} | {} |\n",
                d.source_id,
                escape_md(&d.path),
                d.source_id,
                human_size(d.size),
                fmt_ts(d.mtime)
            ));
        }
        o.push('\n');
    }

    if !r.triage.notes.is_empty() {
        o.push_str("### Catatan\n\n");
        for n in &r.triage.notes {
            o.push_str(&format!("- {}\n", escape_md(n)));
        }
        o.push('\n');
    }
    o
}

/// Render laporan ke HTML mandiri (CSS inline, aman dicetak).
pub fn render_html(r: &CaseReport) -> String {
    let mut o = String::new();
    o.push_str("<!doctype html>\n<html lang=\"id\"><head><meta charset=\"utf-8\">");
    o.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    o.push_str("<title>Laporan Case forlite</title><style>");
    o.push_str(
        "body{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;margin:0;padding:24px;color:#1b2330;background:#fff;line-height:1.45}\
         h1{font-size:24px;margin:0 0 8px}h2{font-size:18px;margin:28px 0 10px;border-bottom:1px solid #d7dde6;padding-bottom:4px}\
         h3{font-size:15px;margin:18px 0 8px}\
         table{border-collapse:collapse;width:100%;margin:8px 0 14px;font-size:13px}\
         th,td{border:1px solid #d7dde6;padding:5px 8px;text-align:left;vertical-align:top}\
         th{background:#f1f4f8}code,pre{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12.5px}\
         code{background:#f1f4f8;padding:1px 4px;border-radius:3px}\
         pre{background:#f6f8fb;border:1px solid #d7dde6;border-radius:6px;padding:10px;overflow:auto;white-space:pre-wrap}\
         .meta{color:#5a6777;font-size:13px}.muted{color:#5a6777}\
         .flag{font-weight:600;color:#0b5d36}.tag{display:inline-block;background:#eef3fa;border:1px solid #d7dde6;border-radius:4px;padding:0 5px;font-size:12px}\
         @media print{body{padding:0}h2{break-after:avoid}table{font-size:11px}}",
    );
    o.push_str("</style></head><body>");
    o.push_str(&format!("<h1>{}</h1>", escape_html(&r.title)));
    o.push_str(&format!(
        "<div class=\"meta\">Dibuat: {} &middot; Case: <code>{}</code> &middot; Schema DB v{}</div>",
        fmt_ts(r.generated_at),
        escape_html(&r.case_path),
        r.schema_version
    ));

    o.push_str("<h2>Ringkasan</h2><table><thead><tr><th>Source</th><th>Volume</th><th>Entry</th><th>File</th><th>Dir</th><th>Terhapus</th><th>Ukuran</th></tr></thead><tbody><tr>");
    o.push_str(&format!(
        "<td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr></tbody></table>",
        r.totals.sources,
        r.totals.volumes,
        r.totals.nodes,
        r.totals.files,
        r.totals.dirs,
        r.totals.deleted,
        human_size(r.totals.bytes)
    ));
    o.push_str(&format!(
        "<p>Flag triage: <b>{}</b> &middot; temuan nama mencurigakan: <b>{}</b> &middot; file terhapus (triage): <b>{}</b></p>",
        r.totals.flags, r.totals.suspicious, r.totals.deleted_files
    ));
    o.push_str(&format!(
        "<p>Timeline: {} s/d {} ({} file bertanggal)</p>",
        r.timeline
            .min_mtime
            .map(fmt_ts)
            .unwrap_or_else(|| "-".into()),
        r.timeline
            .max_mtime
            .map(fmt_ts)
            .unwrap_or_else(|| "-".into()),
        r.timeline.dated_files
    ));

    o.push_str("<h2>Source &amp; Volume</h2>");
    if r.sources.is_empty() {
        o.push_str("<p class=\"muted\">(tidak ada source)</p>");
    }
    for s in &r.sources {
        o.push_str(&format!(
            "<h3>Source #{} &mdash; <code>{}</code></h3>",
            s.id,
            escape_html(&s.path)
        ));
        o.push_str(&format!(
            "<p>Format: <b>{}</b> &middot; ukuran: {} &middot; state: <code>{}</code></p>",
            escape_html(&s.format),
            human_size(s.size),
            escape_html(&s.state)
        ));
        if s.volumes.is_empty() {
            o.push_str("<p class=\"muted\">(tidak ada volume)</p>");
            continue;
        }
        o.push_str("<table><thead><tr><th>#</th><th>FS</th><th>Label</th><th>Offset</th><th>Ukuran</th><th>Entry</th><th>File</th><th>Dir</th><th>Terhapus</th><th>LUKS</th></tr></thead><tbody>");
        for v in &s.volumes {
            let luks = match &v.luks {
                Some(m) => format!(
                    "LUKS{} {} {}/{} ({})",
                    m.version, m.cipher, m.mode, m.key_size, v.luks_status
                ),
                None => "-".to_string(),
            };
            o.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>0x{:x}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                v.idx,
                escape_html(&v.fs_type),
                escape_html(v.label.as_deref().or(v.name.as_deref()).unwrap_or("-")),
                v.offset,
                human_size(v.length),
                v.stats.total,
                v.stats.files,
                v.stats.dirs,
                v.stats.deleted,
                escape_html(&luks)
            ));
        }
        o.push_str("</tbody></table>");
    }

    o.push_str("<h2>Tag</h2>");
    if r.tags.is_empty() {
        o.push_str("<p class=\"muted\">(belum ada tag)</p>");
    } else {
        o.push_str("<table><thead><tr><th>Label</th><th>Path</th><th>Source</th><th>Terhapus</th></tr></thead><tbody>");
        for t in &r.tags {
            o.push_str(&format!(
                "<tr><td><span class=\"tag\">{}</span></td><td><code>src{}:{}</code></td><td>{}</td><td>{}</td></tr>",
                escape_html(&t.label),
                t.source_id,
                escape_html(&t.path),
                t.source_id,
                if t.deleted { "ya" } else { "tidak" }
            ));
        }
        o.push_str("</tbody></table>");
    }

    o.push_str("<h2>Triage CTF</h2>");
    let st = &r.triage.stats;
    o.push_str(&format!(
        "<p>Mode: {} &middot; waktu: {} ms<br>Volume dipindai: {}, dilewati: {}<br>File dipindai: {} ({} byte), byte volume dipindai: {}</p>",
        if r.triage.quick { "quick (tanpa scan byte)" } else { "lengkap" },
        st.elapsed_ms,
        st.volumes_scanned,
        st.volumes_skipped,
        st.files_scanned,
        st.bytes_file_scanned,
        st.bytes_raw_scanned
    ));

    o.push_str(&format!("<h3>Flag ({})</h3>", r.triage.flags.len()));
    if r.triage.flags.is_empty() {
        o.push_str("<p class=\"muted\">(tidak ada flag ditemukan)</p>");
    } else {
        o.push_str("<pre>");
        for f in &r.triage.flags {
            o.push_str(&format!("{}\n", escape_html(&f.value)));
        }
        o.push_str("</pre>");
        o.push_str("<table><thead><tr><th>Flag</th><th>Lokasi</th></tr></thead><tbody>");
        for f in &r.triage.flags {
            let loc = flag_locations_text(f);
            o.push_str(&format!(
                "<tr><td><code class=\"flag\">{}</code></td><td>{}</td></tr>",
                escape_html(&f.value),
                escape_html(&loc)
            ));
        }
        o.push_str("</tbody></table>");
    }

    o.push_str(&format!(
        "<h3>Temuan lain ({})</h3>",
        r.triage.suspicious.len()
    ));
    if r.triage.suspicious.is_empty() {
        o.push_str("<p class=\"muted\">(tidak ada nama mencurigakan)</p>");
    } else {
        o.push_str("<table><thead><tr><th>Path</th><th>Alasan</th><th>Source</th><th>Ukuran</th><th>Terhapus</th></tr></thead><tbody>");
        for n in &r.triage.suspicious {
            o.push_str(&format!(
                "<tr><td><code>src{}:{}</code></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                n.source_id,
                escape_html(&n.path),
                escape_html(&n.reason),
                n.source_id,
                human_size(n.size),
                if n.deleted { "ya" } else { "tidak" }
            ));
        }
        o.push_str("</tbody></table>");
    }

    o.push_str(&format!(
        "<h3>File terhapus ({})</h3>",
        r.triage.deleted.len()
    ));
    if r.triage.deleted.is_empty() {
        o.push_str("<p class=\"muted\">(tidak ada file terhapus)</p>");
    } else {
        o.push_str("<table><thead><tr><th>Path</th><th>Source</th><th>Ukuran</th><th>mtime</th></tr></thead><tbody>");
        for d in &r.triage.deleted {
            o.push_str(&format!(
                "<tr><td><code>src{}:{}</code></td><td>{}</td><td>{}</td><td>{}</td></tr>",
                d.source_id,
                escape_html(&d.path),
                d.source_id,
                human_size(d.size),
                fmt_ts(d.mtime)
            ));
        }
        o.push_str("</tbody></table>");
    }

    if !r.triage.notes.is_empty() {
        o.push_str("<h3>Catatan</h3><ul>");
        for n in &r.triage.notes {
            o.push_str(&format!("<li>{}</li>", escape_html(n)));
        }
        o.push_str("</ul>");
    }
    o.push_str("</body></html>\n");
    o
}

/// Render laporan ke JSON rapi.
pub fn render_json(r: &CaseReport) -> Result<String> {
    Ok(serde_json::to_string_pretty(r)?)
}
