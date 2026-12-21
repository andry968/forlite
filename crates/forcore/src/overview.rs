//! Overview dashboard (M8): agregasi statistik case untuk `/api/overview`.
//! Semua query memakai SQL `GROUP BY` (tanpa query per node) dan hasilnya
//! di-cache oleh server sampai data case berubah.

use std::collections::HashMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db, NoteView};
use crate::triage::TriageReport;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistBucket {
    pub start: i64,
    pub end: i64,
    pub allocated: i64,
    pub deleted: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameCount {
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SizeBucket {
    pub label: String,
    pub count: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeRow {
    pub source_id: i64,
    pub volume_id: i64,
    pub idx: i64,
    pub source_path: String,
    pub fs_type: String,
    pub label: Option<String>,
    pub name: Option<String>,
    pub files: i64,
    pub dirs: i64,
    pub deleted: i64,
    pub bytes: i64,
    pub luks_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRow {
    pub node_id: i64,
    pub volume_id: i64,
    pub source_id: i64,
    pub path: String,
    pub name: String,
    pub size: i64,
    pub mtime: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagRow {
    pub id: i64,
    pub node_id: i64,
    pub label: String,
    pub created_at: i64,
    pub path: String,
    pub name: String,
    pub volume_id: i64,
    pub source_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteRow {
    pub id: i64,
    pub node_id: i64,
    pub body: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub path: String,
    pub name: String,
    pub volume_id: i64,
    pub source_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceState {
    pub id: i64,
    pub path: String,
    pub state: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TriSummary {
    pub ran: bool,
    pub flags: usize,
    pub suspicious: usize,
    pub deleted_files: usize,
    pub mismatch: usize,
    pub encrypted: usize,
    pub interesting: usize,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub generated_at: i64,
    pub sources: usize,
    pub volumes: usize,
    pub locked_volumes: usize,
    pub entries: i64,
    pub files: i64,
    pub dirs: i64,
    pub deleted: i64,
    pub bytes: i64,
    pub tag_count: usize,
    pub note_count: usize,
    pub indexing: bool,
    pub timeline_min: Option<i64>,
    pub timeline_max: Option<i64>,
    pub dated_files: i64,
    pub histogram: Vec<HistBucket>,
    pub extensions: Vec<NameCount>,
    pub sizes: Vec<SizeBucket>,
    pub per_volume: Vec<VolumeRow>,
    pub top_largest: Vec<FileRow>,
    pub recent: Vec<FileRow>,
    pub tags_recent: Vec<TagRow>,
    pub tags_by_label: Vec<NameCount>,
    pub locked: Vec<VolumeRow>,
    pub source_states: Vec<SourceState>,
    pub notes: Vec<NoteRow>,
    pub triage: TriSummary,
    pub triage_report: Option<TriageReport>,
}

fn file_rows(db: &Db, sql: &str) -> Result<Vec<FileRow>> {
    let mut stmt = db.conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(FileRow {
            node_id: r.get(0)?,
            volume_id: r.get(1)?,
            source_id: r.get(2)?,
            path: r.get(3)?,
            name: r.get(4)?,
            size: r.get(5)?,
            mtime: r.get(6)?,
            deleted: r.get::<_, i64>(7)? != 0,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

const FILE_SELECT: &str = "SELECT n.id, n.volume_id, v.source_id, n.path, n.name, n.size, n.mtime, n.deleted
     FROM node n JOIN volume v ON v.id = n.volume_id
     WHERE n.kind=1";

/// Hitung statistik overview dari DB (+ hasil triage terakhir bila ada).
pub fn build(db: &Db, triage: Option<&TriageReport>) -> Result<Overview> {
    let sources = db.sources()?;
    let mut per_volume: Vec<VolumeRow> = Vec::new();
    let mut locked: Vec<VolumeRow> = Vec::new();
    let mut source_states: Vec<SourceState> = Vec::new();
    let mut entries = 0i64;
    let mut files = 0i64;
    let mut dirs = 0i64;
    let mut deleted = 0i64;
    let mut bytes = 0i64;
    let mut indexing = false;
    let mut volume_count = 0usize;

    for s in &sources {
        if s.state == "queued" || s.state == "indexing" {
            indexing = true;
        }
        source_states.push(SourceState {
            id: s.id,
            path: s.path.clone(),
            state: s.state.clone(),
            error: s.error.clone(),
        });
        for v in db.volumes(s.id)? {
            volume_count += 1;
            let st = db.stats(v.id)?;
            entries += st.total;
            files += st.files;
            dirs += st.dirs;
            deleted += st.deleted;
            bytes += st.bytes;
            let row = VolumeRow {
                source_id: s.id,
                volume_id: v.id,
                idx: v.idx,
                source_path: s.path.clone(),
                fs_type: v.fs_type.clone(),
                label: v.label.clone(),
                name: v.name.clone(),
                files: st.files,
                dirs: st.dirs,
                deleted: st.deleted,
                bytes: st.bytes,
                luks_locked: v.fs_type == "luks",
            };
            if row.luks_locked {
                locked.push(row.clone());
            }
            per_volume.push(row);
        }
    }
    let locked_volumes = locked.len();

    // Timeline range + histogram aktivitas: bucket diselaraskan dari mtime
    // pertama, hanya bucket yang benar-benar berisi file yang dikembalikan
    // (celah kosong otomatis dilewati), dan bucket terakhir berhenti tepat di
    // aktivitas terakhir (bukan dibulatkan sampai "sekarang").
    let (tmin, tmax, dated_files) = db.timeline_range()?;
    let mut histogram: Vec<HistBucket> = Vec::new();
    if let (Some(lo), Some(hi)) = (tmin, tmax) {
        let span = (hi - lo).max(1);
        let bucket: i64 = if span <= 2 * 86400 {
            3600
        } else if span <= 90 * 86400 {
            86400
        } else {
            7 * 86400
        };
        let mut stmt = db.conn.prepare(
            "SELECT ?2 + ((mtime - ?2) / ?1) * ?1 AS b,
                    SUM(CASE WHEN deleted=0 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN deleted=1 THEN 1 ELSE 0 END)
             FROM node WHERE kind=1 AND mtime > 0 GROUP BY b ORDER BY b",
        )?;
        let rows = stmt.query_map([bucket, lo], |r| {
            let start: i64 = r.get(0)?;
            Ok(HistBucket {
                start,
                end: (start + bucket).min(hi),
                allocated: r.get(1)?,
                deleted: r.get(2)?,
            })
        })?;
        histogram = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        // Batasi ke 72 bucket aktivitas supaya grafik tetap terbaca & ringan.
        if histogram.len() > 72 {
            let factor = (histogram.len() + 71) / 72;
            let mut merged: Vec<HistBucket> = Vec::new();
            for (i, b) in histogram.into_iter().enumerate() {
                let idx = i / factor;
                if merged.len() <= idx {
                    merged.push(HistBucket {
                        start: b.start,
                        end: b.end,
                        allocated: 0,
                        deleted: 0,
                    });
                }
                let m = &mut merged[idx];
                m.end = b.end;
                m.allocated += b.allocated;
                m.deleted += b.deleted;
            }
            histogram = merged;
        }
    }

    // Distribusi ekstensi: ambil nama file sekali, hitung di memori.
    let mut ext_counts: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = db
            .conn
            .prepare("SELECT name FROM node WHERE kind=1")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for name in rows {
            let name = name?;
            let ext = match name.rfind('.') {
                Some(i) if i + 1 < name.len() && i > 0 => {
                    name[i + 1..].to_ascii_lowercase()
                }
                _ => "(none)".to_string(),
            };
            *ext_counts.entry(ext).or_insert(0) += 1;
        }
    }
    let mut ext_all: Vec<NameCount> = ext_counts
        .into_iter()
        .map(|(name, count)| NameCount { name, count })
        .collect();
    ext_all.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    let mut extensions: Vec<NameCount> = Vec::new();
    let mut other = 0i64;
    for (i, e) in ext_all.into_iter().enumerate() {
        if i < 8 {
            extensions.push(e);
        } else {
            other += e.count;
        }
    }
    if other > 0 {
        extensions.push(NameCount {
            name: "other".into(),
            count: other,
        });
    }

    // Distribusi ukuran file (6 bucket tetap).
    let mut sizes: Vec<SizeBucket> = Vec::new();
    {
        let mut stmt = db.conn.prepare(
            "SELECT CASE
                WHEN size < 4096 THEN 0
                WHEN size < 65536 THEN 1
                WHEN size < 1048576 THEN 2
                WHEN size < 16777216 THEN 3
                WHEN size < 268435456 THEN 4
                ELSE 5 END AS b,
               COUNT(*), COALESCE(SUM(size),0)
             FROM node WHERE kind=1 GROUP BY b ORDER BY b",
        )?;
        let mut counts = [0i64; 6];
        let mut sums = [0i64; 6];
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (b, c, s) = row?;
            if (0..6).contains(&b) {
                counts[b as usize] = c;
                sums[b as usize] = s;
            }
        }
        let labels = ["<4 KB", "4–64 KB", "64 KB–1 MB", "1–16 MB", "16–256 MB", ">256 MB"];
        for (i, label) in labels.iter().enumerate() {
            sizes.push(SizeBucket {
                label: label.to_string(),
                count: counts[i],
                bytes: sums[i],
            });
        }
    }

    let top_largest = file_rows(
        db,
        &format!(
            "{FILE_SELECT} AND n.deleted=0 ORDER BY n.size DESC, n.id DESC LIMIT 10"
        ),
    )?;
    let recent = file_rows(
        db,
        &format!(
            "{FILE_SELECT} AND n.mtime > 0 ORDER BY n.mtime DESC, n.id DESC LIMIT 10"
        ),
    )?;

    let all_tags = db.all_tags()?;
    let tag_count = all_tags.len();
    let mut label_counts: HashMap<String, i64> = HashMap::new();
    for t in &all_tags {
        *label_counts.entry(t.label.clone()).or_insert(0) += 1;
    }
    let mut tags_by_label: Vec<NameCount> = label_counts
        .into_iter()
        .map(|(name, count)| NameCount { name, count })
        .collect();
    tags_by_label.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    let mut tag_sorted = all_tags;
    tag_sorted.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
    let tags_recent: Vec<TagRow> = tag_sorted
        .into_iter()
        .take(12)
        .map(|t| TagRow {
            id: t.id,
            node_id: t.node_id,
            label: t.label,
            created_at: t.created_at,
            path: t.path,
            name: t.name,
            volume_id: t.volume_id,
            source_id: t.source_id,
            deleted: t.deleted,
        })
        .collect();

    let notes_all: Vec<NoteView> = db.all_notes()?;
    let note_count = notes_all.len();
    let notes: Vec<NoteRow> = notes_all
        .into_iter()
        .take(20)
        .map(|n| NoteRow {
            id: n.id,
            node_id: n.node_id,
            body: n.body,
            created_at: n.created_at,
            updated_at: n.updated_at,
            path: n.path,
            name: n.name,
            volume_id: n.volume_id,
            source_id: n.source_id,
            deleted: n.deleted,
        })
        .collect();

    let mut triage_summary = TriSummary::default();
    let triage_report = triage.cloned();
    if let Some(tr) = triage {
        triage_summary.ran = true;
        triage_summary.flags = tr.flags.len();
        triage_summary.suspicious = tr.suspicious.len();
        triage_summary.deleted_files = tr.deleted.len();
        triage_summary.mismatch = tr.mismatch.len();
        triage_summary.encrypted = tr.encrypted.len();
        triage_summary.interesting = tr.interesting.len();
        triage_summary.notes = tr.notes.clone();
    }

    Ok(Overview {
        generated_at: now_secs(),
        sources: sources.len(),
        volumes: volume_count,
        locked_volumes,
        entries,
        files,
        dirs,
        deleted,
        bytes,
        tag_count,
        note_count,
        indexing,
        timeline_min: tmin,
        timeline_max: tmax,
        dated_files,
        histogram,
        extensions,
        sizes,
        per_volume,
        top_largest,
        recent,
        tags_recent,
        tags_by_label,
        locked,
        source_states,
        notes,
        triage: triage_summary,
        triage_report,
    })
}
