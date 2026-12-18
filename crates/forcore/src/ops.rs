//! Operasi tingkat tinggi yang dipakai bersama CLI dan server.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use crate::db::Db;
use crate::image::Image;
use crate::index::{index_volume, IndexOpts};
use crate::{cache, fsprobe, partition, Format};

pub struct AddSummary {
    pub source_id: i64,
    pub logs: Vec<String>,
    pub entries: u64,
}

fn cache_root(case: &Path) -> PathBuf {
    let stem = case
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "case".into());
    let mut p = case.to_path_buf();
    p.set_file_name(format!(".{stem}.cache"));
    p
}

fn sanitize_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn resolve_work_path(
    db: &Db,
    source_id: i64,
    img: &Image,
    case: &Path,
    logs: &mut Vec<String>,
) -> Result<PathBuf> {
    if img.format == Format::Raw || !img.native_readable() {
        return Ok(img.path.clone());
    }
    let dir = cache_root(case);
    std::fs::create_dir_all(&dir)?;
    let fname = img
        .path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".into());
    let out = dir.join(format!("src{source_id}_{}.raw", sanitize_name(&fname)));
    if !out.exists() {
        let t0 = std::time::Instant::now();
        cache::materialize_raw(img, &out)?;
        logs.push(format!(
            "raw sparse cache ditulis dalam {} ms",
            t0.elapsed().as_millis()
        ));
    }
    db.set_source_work_path(source_id, &out.to_string_lossy())?;
    Ok(out)
}

pub fn add_source(db: &mut Db, image_path: &Path, case: &Path) -> Result<AddSummary> {
    let img = Image::open(image_path)?;
    let mut logs = Vec::new();
    logs.push(format!(
        "source : {} ({} {}, virtual {:.1} MB, file {:.1} MB)",
        img.path.display(),
        img.format.as_str(),
        img.backend_name(),
        img.size as f64 / (1024.0 * 1024.0),
        img.file_size as f64 / (1024.0 * 1024.0),
    ));

    let source_id = db.add_source(
        &img.path.to_string_lossy(),
        img.format.as_str(),
        img.size as i64,
    )?;
    db.set_source_state(source_id, "indexing", None)?;

    let work_path = resolve_work_path(db, source_id, &img, case, &mut logs)?;

    let vols = partition::detect(&img)?;
    if vols.is_empty() {
        bail!("tidak ada volume yang terdeteksi");
    }

    let mut total_entries = 0u64;
    for v in &vols {
        let info = fsprobe::probe(&img, v.offset)?;
        let vol_id = db.add_volume(
            source_id,
            v.index as i64,
            v.offset as i64,
            v.length as i64,
            info.kind.as_str(),
            info.label.as_deref(),
            info.uuid.as_deref(),
        )?;
        logs.push(format!(
            "volume : #{} offset={} len={:.1}MB fs={}{}{}",
            v.index,
            v.offset,
            v.length as f64 / (1024.0 * 1024.0),
            info.kind.as_str(),
            info.label
                .as_ref()
                .map(|l| format!(" label={l}"))
                .unwrap_or_default(),
            if v.scheme == "whole" { "" } else { " (partisi)" }
        ));

        if !info.kind.tsk_indexable() {
            logs.push(format!(
                "         -> dilewati: fs {} belum didukung indexer",
                info.kind.as_str()
            ));
            continue;
        }

        let opts = IndexOpts {
            sector_offset: v.offset / 512,
            fs_type: None,
        };
        match index_volume(db, vol_id, &work_path, &opts) {
            Ok(s) => {
                total_entries += s.entries;
                let eps = if s.elapsed_ms > 0 {
                    s.entries as f64 / (s.elapsed_ms as f64 / 1000.0)
                } else {
                    0.0
                };
                logs.push(format!(
                    "index  : {} entry ({} dir, {} file, {} deleted) dalam {} ms  [{:.0} entry/s]",
                    s.entries, s.dirs, s.files, s.deleted, s.elapsed_ms, eps
                ));
            }
            Err(e) => logs.push(format!("index  : GAGAL: {e:#}")),
        }
    }

    db.set_source_state(source_id, "ready", None)?;
    Ok(AddSummary {
        source_id,
        logs,
        entries: total_entries,
    })
}

/// Baca maksimal `max` byte pertama dari sebuah file di dalam image lewat `icat`.
/// Proses `icat` dimatikan begitu data yang diminta cukup, jadi file 10 GB
/// tidak pernah dibaca utuh hanya untuk preview.
pub fn read_file_head(
    work_path: &str,
    sector_offset: u64,
    inode: i64,
    max: usize,
) -> Result<Vec<u8>> {
    let mut child = Command::new("icat")
        .arg("-o")
        .arg(sector_offset.to_string())
        .arg(work_path)
        .arg(inode.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("gagal menjalankan `icat`")?;

    let mut out = Vec::with_capacity(max.min(1 << 20));
    if let Some(stdout) = child.stdout.take() {
        use std::io::Read;
        let mut r = stdout.take(max as u64);
        let _ = r.read_to_end(&mut out);
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(out)
}
