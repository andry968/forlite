//! Operasi tingkat tinggi yang dipakai bersama CLI dan server.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use crate::db::{Db, NodeRec, SourceRec, VolumeRec};
use crate::ext4::Ext4;
use crate::image::Image;
use crate::index::{index_ext4, index_volume, IndexOpts, IndexStats};
use crate::partition;
use crate::view::{view_for_volume, View};
use crate::{cache, fsprobe, Format};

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

/// TSK (`fls`/`icat`) butuh file raw di disk. Untuk raw dipakai apa adanya;
/// untuk VDI/VMDK dibuat cache raw sparse hanya kalau memang ada volume yang
/// butuh TSK (mis. NTFS/FAT di dalam VDI). Volume ext4/squashfs/cpio tidak
/// pernah memicu cache ini.
fn ensure_work_path(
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

/// Satu volume kandidat (partisi atau logical volume) yang akan di-index.
struct Candidate {
    offset: u64,
    length: u64,
    segments: Option<Vec<crate::view::Segment>>,
    name: Option<String>,
    scheme: String,
}

fn expand_lvm(
    img: &Image,
    view: &View<'_>,
    base_scheme: &str,
    out: &mut Vec<Candidate>,
    logs: &mut Vec<String>,
) {
    match crate::lvm::logical_volumes(img, view) {
        Ok(lvs) => {
            for mut lv in lvs {
                // Offset di metadata relatif terhadap awal PV; tambahkan posisi
                // PV di dalam image supaya View::mapped membaca alamat benar.
                for seg in &mut lv.segments {
                    seg.poff += view.base;
                }
                logs.push(format!(
                    "lvm    : {} {} ({:.1} MB, {} segmen, {} extent)",
                    base_scheme,
                    lv.name,
                    lv.size as f64 / (1024.0 * 1024.0),
                    lv.segments.len(),
                    lv.extents
                ));
                out.push(Candidate {
                    offset: 0,
                    length: lv.size,
                    segments: Some(lv.segments),
                    name: Some(lv.name),
                    scheme: "lvm".into(),
                });
            }
        }
        Err(e) => logs.push(format!("lvm    : gagal membaca metadata: {e:#}")),
    }
}

fn index_native_ext(db: &mut Db, vol_id: i64, view: View<'_>) -> Result<IndexStats> {
    index_ext4(db, vol_id, view)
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

    let parts = partition::detect(&img)?;
    if parts.is_empty() {
        db.set_source_state(source_id, "error", Some("tidak ada volume yang terdeteksi"))?;
        bail!("tidak ada volume yang terdeteksi");
    }

    // 1) Kumpulkan volume kandidat: partisi biasa, lalu pecah LVM2 jadi LV.
    let mut cands: Vec<Candidate> = Vec::new();
    for p in &parts {
        let view = View::plain(&img, p.offset, p.length);
        let info = fsprobe::probe_view(&view, 0)?;
        if info.kind == fsprobe::FsKind::Lvm2 {
            expand_lvm(&img, &view, &p.scheme, &mut cands, &mut logs);
        } else {
            cands.push(Candidate {
                offset: p.offset,
                length: p.length,
                segments: None,
                name: p.label.clone(),
                scheme: p.scheme.clone(),
            });
        }
    }

    // 2) Tambahkan volume ke DB dan index yang didukung.
    let mut total_entries = 0u64;
    let mut work_path: Option<PathBuf> = None;
    for (idx, c) in cands.iter().enumerate() {
        let view = view_for_volume(&img, c.offset, c.length, c.segments.clone());
        let info = fsprobe::probe_view(&view, 0)?;
        let map_json = c
            .segments
            .as_ref()
            .map(|s| serde_json::to_string(s).unwrap_or_default());
        let label = info.label.clone().or_else(|| c.name.clone());
        let vol_id = db.add_volume(
            source_id,
            idx as i64,
            c.offset as i64,
            c.length as i64,
            info.kind.as_str(),
            label.as_deref(),
            info.uuid.as_deref(),
            c.name.as_deref(),
            map_json.as_deref(),
        )?;
        logs.push(format!(
            "volume : #{} offset={} len={:.1}MB fs={}{}{}{}",
            idx,
            c.offset,
            c.length as f64 / (1024.0 * 1024.0),
            info.kind.as_str(),
            label
                .as_ref()
                .map(|l| format!(" label={l}"))
                .unwrap_or_default(),
            if c.segments.is_some() { " (lvm)" } else { "" },
            if c.scheme == "whole" || c.scheme == "lvm" {
                String::new()
            } else {
                format!(" ({})", c.scheme)
            },
        ));

        let stats_res: Result<Option<IndexStats>> = match info.kind {
            fsprobe::FsKind::Ext => match index_native_ext(db, vol_id, view) {
                Ok(s) => Ok(Some(s)),
                Err(e) => {
                    logs.push(format!("index  : ext native gagal: {e:#}"));
                    Ok(None)
                }
            },
            k if k.tsk_indexable() => {
                // Hanya jalur TSK (NTFS/FAT) yang mungkin butuh cache raw.
                let wp = match &work_path {
                    Some(p) => p.clone(),
                    None => {
                        let p = ensure_work_path(db, source_id, &img, case, &mut logs)?;
                        work_path = Some(p.clone());
                        p
                    }
                };
                if c.segments.is_some() {
                    logs.push(
                        "         -> dilewati: NTFS/FAT di dalam LVM belum didukung TSK".into(),
                    );
                    Ok(None)
                } else {
                    let opts = IndexOpts {
                        sector_offset: c.offset / 512,
                        fs_type: None,
                    };
                    match index_volume(db, vol_id, &wp, &opts) {
                        Ok(s) => Ok(Some(s)),
                        Err(e) => {
                            logs.push(format!("index  : TSK gagal: {e:#}"));
                            Ok(None)
                        }
                    }
                }
            }
            fsprobe::FsKind::Squashfs => match crate::squashfs::index_squashfs(db, vol_id, view) {
                Ok(s) => Ok(Some(s)),
                Err(e) => {
                    logs.push(format!("index  : squashfs gagal: {e:#}"));
                    Ok(None)
                }
            },
            fsprobe::FsKind::Cpio => match crate::cpio::index_cpio(db, vol_id, view) {
                Ok(s) => Ok(Some(s)),
                Err(e) => {
                    logs.push(format!("index  : cpio gagal: {e:#}"));
                    Ok(None)
                }
            },
            other => {
                logs.push(format!(
                    "         -> dilewati: fs {} belum didukung indexer",
                    other.as_str()
                ));
                Ok(None)
            }
        };
        if let Ok(Some(s)) = stats_res {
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
            // Indeks isi teks ke FTS5 (otomatis, ringan: hanya file teks kecil).
            if s.files > 0 {
                if let (Some(vol_rec), Some(src_rec)) = (
                    db.volume_by_id(vol_id)?,
                    db.source_by_id(source_id)?,
                ) {
                    match crate::textindex::index_volume_text(db, &img, &src_rec, &vol_rec) {
                        Ok(fs) => logs.push(format!(
                            "ftsfull: {} file teks ({} KB) diindeks dalam {} ms",
                            fs.files_indexed,
                            fs.bytes / 1024,
                            fs.elapsed_ms
                        )),
                        Err(e) => logs.push(format!("ftsfull: gagal indeks teks: {e:#}")),
                    }
                }
            }
        }
    }

    // Prefix lvm untuk laporan sudah dicetak sebelum volume; rapikan urutan
    // supaya baris volume tetap setelah info LVM.
    db.set_source_state(source_id, "ready", None)?;
    Ok(AddSummary {
        source_id,
        logs,
        entries: total_entries,
    })
}

/// Buka `Image` dan buat `View` untuk sebuah volume dari DB.
pub fn open_view_from_records<'a>(
    img: &'a Image,
    vol: &VolumeRec,
) -> View<'a> {
    view_for_volume(
        img,
        vol.offset as u64,
        vol.length as u64,
        vol.segments(),
    )
}

/// Baca maksimal `max` byte pertama dari sebuah node di dalam volume.
/// ext4/squashfs/cpio dibaca native lewat `View`; NTFS/FAT jatuh ke `icat`.
pub fn read_node_head(
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    max: usize,
) -> Result<Vec<u8>> {
    let img = Image::open(&src.path)
        .with_context(|| format!("tidak bisa membuka source {}", src.path))?;
    let view = open_view_from_records(&img, vol);
    match vol.fs_type.as_str() {
        "ext" => {
            let fs = Ext4::open(view)?;
            fs.read_file_by_ino(node.inode as u32, max)
        }
        "squashfs" => crate::squashfs::read_node(&view, node.inode, max),
        "cpio" => crate::cpio::read_node(&view, node.inode, max),
        _ => icat_head(src.work(), vol.offset as u64 / 512, node.inode, max),
    }
}

/// Fallback TSK: baca head file lewat `icat` (proses dimatikan setelah cukup).
pub fn icat_head(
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

/// Versi lama yang masih dipakai pemanggil luar; bungkus `icat_head`.
pub fn read_file_head(
    work_path: &str,
    sector_offset: u64,
    inode: i64,
    max: usize,
) -> Result<Vec<u8>> {
    icat_head(work_path, sector_offset, inode, max)
}

// Re-export kecil supaya pemanggil lama tidak perlu diubah.
pub use crate::view::Segment;
