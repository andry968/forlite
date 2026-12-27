//! Operasi tingkat tinggi yang dipakai bersama CLI dan server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use anyhow::{bail, Context, Result};

use crate::db::{Db, NodeRec, RemoveSourceInfo, SourceRec, VolumeRec};
use crate::ext4::Ext4;
use crate::image::Image;
use crate::index::{index_ext4, index_volume, IndexOpts, IndexStats};
use crate::luks::{self, CryptCtx, LuksMeta};
use crate::partition;
use crate::view::{view_for_volume, View};
use crate::{cache, fsprobe, Format};

/// Opsi tambahan saat menambah source (mis. passphrase LUKS).
#[derive(Debug, Clone, Default)]
pub struct AddOpts {
    pub passphrase: Option<String>,
}

pub struct AddSummary {
    pub source_id: i64,
    pub logs: Vec<String>,
    pub entries: u64,
    /// Konteks kunci LUKS yang baru di-unlock saat add (hanya di memori).
    pub unlocked: Vec<(i64, Arc<CryptCtx>)>,
}

/// Ringkasan unlock volume LUKS untuk CLI/server.
pub struct UnlockSummary {
    pub volume_id: i64,
    pub fs_type: String,
    pub label: Option<String>,
    pub entries: u64,
    pub logs: Vec<String>,
    pub ctx: Arc<CryptCtx>,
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
            "raw sparse cache written in {} ms",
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
        Err(e) => logs.push(format!("lvm    : failed to read metadata: {e:#}")),
    }
}

/// Index satu volume (reader native lewat `View`, atau fallback TSK) lalu
/// indeks teksnya ke FTS5. `allow_tsk=false` dipakai untuk fs di dalam LUKS
/// karena TSK tidak bisa membaca View terdekripsi tanpa cache raw.
#[allow(clippy::too_many_arguments)]
fn index_fs_view(
    db: &mut Db,
    img: &Image,
    src: &SourceRec,
    vol: &VolumeRec,
    view: &View<'_>,
    allow_tsk: bool,
    case: &Path,
    work_path: &mut Option<PathBuf>,
    logs: &mut Vec<String>,
) -> Result<Option<IndexStats>> {
    let fs = vol.fs_type.as_str();
    let stats: Option<IndexStats> = match fs {
        "ext" => match index_ext4(db, vol.id, view.clone()) {
            Ok(s) => Some(s),
            Err(e) => {
                logs.push(format!("index  : native ext failed: {e:#}"));
                None
            }
        },
        "squashfs" => match crate::squashfs::index_squashfs(db, vol.id, view.clone()) {
            Ok(s) => Some(s),
            Err(e) => {
                logs.push(format!("index  : squashfs failed: {e:#}"));
                None
            }
        },
        "cpio" => match crate::cpio::index_cpio(db, vol.id, view.clone()) {
            Ok(s) => Some(s),
            Err(e) => {
                logs.push(format!("index  : cpio failed: {e:#}"));
                None
            }
        },
        "ntfs" | "fat" | "exfat" => {
            let native = match fs {
                "ntfs" => crate::ntfs::index_ntfs(db, vol.id, view.clone()),
                "fat" => crate::fat::index_fat(db, vol.id, view.clone()),
                _ => crate::exfat::index_exfat(db, vol.id, view.clone()),
            };
            match native {
                Ok(s) => Some(s),
                Err(e) => {
                    logs.push(format!("index  : native {fs} failed: {e:#}"));
                    if !allow_tsk {
                        logs.push(format!(
                            "index  : fs {fs} inside LUKS is not supported by TSK (needs native reader)"
                        ));
                        None
                    } else if vol.segments().is_some() {
                        logs.push(format!("index  : {fs} inside LVM is not supported by TSK"));
                        None
                    } else {
                        let wp = match work_path {
                            Some(p) => p.clone(),
                            None => {
                                let p = ensure_work_path(db, vol.source_id, img, case, logs)?;
                                *work_path = Some(p.clone());
                                p
                            }
                        };
                        let iopts = IndexOpts {
                            sector_offset: vol.offset as u64 / 512,
                            fs_type: None,
                        };
                        match index_volume(db, vol.id, &wp, &iopts) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                logs.push(format!("index  : TSK failed: {e:#}"));
                                None
                            }
                        }
                    }
                }
            }
        }
        other => {
            logs.push(format!(
                "index  : skipped: fs {other} is not supported by the indexer"
            ));
            None
        }
    };

    if let Some(s) = &stats {
        let eps = if s.elapsed_ms > 0 {
            s.entries as f64 / (s.elapsed_ms as f64 / 1000.0)
        } else {
            0.0
        };
        logs.push(format!(
            "index  : {} entries ({} dirs, {} files, {} deleted) in {} ms  [{:.0} entries/s]",
            s.entries, s.dirs, s.files, s.deleted, s.elapsed_ms, eps
        ));
        if s.files > 0 {
            let mut src_eff = src.clone();
            if let Some(wp) = work_path {
                src_eff.work_path = Some(wp.to_string_lossy().to_string());
            }
            match crate::textindex::index_volume_text(db, view, &src_eff, vol) {
                Ok(fs_stats) => logs.push(format!(
                    "ftsfull: {} text files ({} KB) indexed in {} ms",
                    fs_stats.files_indexed,
                    fs_stats.bytes / 1024,
                    fs_stats.elapsed_ms
                )),
                Err(e) => logs.push(format!("ftsfull: text index failed: {e:#}")),
            }
        }
    }
    Ok(stats)
}

pub fn add_source(db: &mut Db, image_path: &Path, case: &Path) -> Result<AddSummary> {
    add_source_opts(db, image_path, case, &AddOpts::default())
}

pub fn add_source_opts(
    db: &mut Db,
    image_path: &Path,
    case: &Path,
    opts: &AddOpts,
) -> Result<AddSummary> {
    add_source_opts_progress(db, image_path, case, opts, &mut |_, _, _| {})
}

/// Seperti `add_source_opts`, dengan callback progres `(stage, done, total)`
/// untuk event SSE (progress bar di landing page).
pub fn add_source_opts_progress(
    db: &mut Db,
    image_path: &Path,
    case: &Path,
    opts: &AddOpts,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<AddSummary> {
    progress("opening image", 0, 100);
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

    progress("detecting partitions", 4, 100);
    let parts = partition::detect(&img)?;
    if parts.is_empty() {
        db.set_source_state(source_id, "error", Some("no volumes detected"))?;
        bail!("no volumes detected");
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
    let mut unlocked: Vec<(i64, Arc<CryptCtx>)> = Vec::new();
    let src_rec = db
        .source_by_id(source_id)?
        .context("new source missing from DB")?;

    let n_cands = cands.len().max(1) as u64;
    let step = (84 / n_cands).max(1);
    for (idx, c) in cands.iter().enumerate() {
        let done_start = 8 + idx as u64 * step;
        let done_end = (8 + (idx as u64 + 1) * step).min(92);
        progress(
            &format!("indexing volume {} of {}", idx + 1, n_cands),
            done_start,
            100,
        );
        let view = view_for_volume(&img, c.offset, c.length, c.segments.clone());
        let mut info = fsprobe::probe_view(&view, 0)?;
        let mut luks_meta: Option<LuksMeta> = None;
        let mut inner_view: Option<View<'_>> = None;
        let mut unlocked_ctx: Option<Arc<CryptCtx>> = None;
        let mut locked_luks = false;

        if info.kind == fsprobe::FsKind::Luks {
            match luks::read_meta(&view) {
                Ok(meta) => {
                    logs.push(format!(
                        "luks   : volume #{} LUKS{} uuid={} cipher={}-{} sector={}",
                        idx, meta.version, meta.uuid, meta.cipher, meta.mode, meta.sector_size
                    ));
                    luks_meta = Some(meta);
                    match opts.passphrase.as_deref().filter(|p| !p.is_empty()) {
                        Some(pass) => match luks::unlock(&view, pass) {
                            Ok(u) => match luks::data_view(&view, &u.header.meta, u.ctx.clone()) {
                                Ok(dv) => match fsprobe::probe_view(&dv, 0) {
                                    Ok(inner) => {
                                        logs.push(format!(
                                            "luks   : volume #{} unlocked -> fs {}",
                                            idx,
                                            inner.kind.as_str()
                                        ));
                                        info = inner;
                                        inner_view = Some(dv);
                                        unlocked_ctx = Some(u.ctx);
                                    }
                                    Err(e) => {
                                        logs.push(format!("luks   : inner fs probe failed: {e:#}"));
                                        locked_luks = true;
                                    }
                                },
                                Err(e) => {
                                    logs.push(format!("luks   : data_view failed: {e:#}"));
                                    locked_luks = true;
                                }
                            },
                            Err(e) => {
                                logs.push(format!("luks   : volume #{} unlock failed: {e:#}", idx));
                                locked_luks = true;
                            }
                        },
                        None => {
                            logs.push(format!(
                                "luks   : volume #{} locked (no passphrase given)",
                                idx
                            ));
                            locked_luks = true;
                        }
                    }
                }
                Err(e) => {
                    logs.push(format!("luks   : failed to parse header: {e:#}"));
                    locked_luks = true;
                }
            }
        }

        let fs_type = if locked_luks || info.kind == fsprobe::FsKind::Luks {
            "luks"
        } else {
            info.kind.as_str()
        };
        let label = if inner_view.is_some() {
            info.label.clone().or_else(|| c.name.clone())
        } else if let Some(m) = &luks_meta {
            m.label.clone().or_else(|| c.name.clone())
        } else {
            info.label.clone().or_else(|| c.name.clone())
        };
        let uuid = if inner_view.is_some() {
            info.uuid
                .clone()
                .or_else(|| luks_meta.as_ref().map(|m| m.uuid.clone()))
        } else if let Some(m) = &luks_meta {
            Some(m.uuid.clone())
        } else {
            info.uuid.clone()
        };
        let map_json = c
            .segments
            .as_ref()
            .map(|s| serde_json::to_string(s).unwrap_or_default());
        let luks_json = luks_meta
            .as_ref()
            .map(|m| serde_json::to_string(m).unwrap_or_default());

        let vol_id = db.add_volume(
            source_id,
            idx as i64,
            c.offset as i64,
            c.length as i64,
            fs_type,
            label.as_deref(),
            uuid.as_deref(),
            c.name.as_deref(),
            map_json.as_deref(),
            luks_json.as_deref(),
        )?;
        logs.push(format!(
            "volume : #{} offset={} len={:.1}MB fs={}{}{}{}{}",
            idx,
            c.offset,
            c.length as f64 / (1024.0 * 1024.0),
            fs_type,
            label
                .as_ref()
                .map(|l| format!(" label={l}"))
                .unwrap_or_default(),
            if c.segments.is_some() { " (lvm)" } else { "" },
            if luks_meta.is_some() {
                format!(
                    " (luks{}{})",
                    luks_meta.as_ref().unwrap().version,
                    if fs_type == "luks" { ", locked" } else { "" }
                )
            } else {
                String::new()
            },
            if c.scheme == "whole" || c.scheme == "lvm" {
                String::new()
            } else {
                format!(" ({})", c.scheme)
            },
        ));
        if let Some(ctx) = unlocked_ctx {
            unlocked.push((vol_id, ctx));
        }

        let vol_rec = db
            .volume_by_id(vol_id)?
            .context("new volume missing from DB")?;
        let index_view = inner_view.as_ref().unwrap_or(&view);
        let is_luks = luks_meta.is_some();
        let allow_tsk = !is_luks;
        if fs_type == "luks" {
            logs.push("index  : skipped (LUKS locked)".into());
            progress(
                &format!("volume {} locked (skipped)", idx + 1),
                done_end,
                100,
            );
            continue;
        }
        match index_fs_view(
            db,
            &img,
            &src_rec,
            &vol_rec,
            index_view,
            allow_tsk,
            case,
            &mut work_path,
            &mut logs,
        ) {
            Ok(Some(s)) => total_entries += s.entries,
            Ok(None) => {}
            Err(e) => logs.push(format!("index  : failed: {e:#}")),
        }
        progress(
            &format!("indexed volume {} of {}", idx + 1, n_cands),
            done_end,
            100,
        );
    }

    progress("finalizing", 96, 100);
    db.set_source_state(source_id, "ready", None)?;
    progress("ready", 100, 100);
    Ok(AddSummary {
        source_id,
        logs,
        entries: total_entries,
        unlocked,
    })
}

/// Hapus source dari case (volume, node, tag, note, FTS, cache artefak) tanpa
/// menyentuh file evidence asli. Raw sparse cache milik source (jika ada) di
/// dalam direktori cache case ikut dibersihkan.
pub fn remove_source(db: &Db, case: &Path, source_id: i64) -> Result<RemoveSourceInfo> {
    let src = db
        .source_by_id(source_id)?
        .with_context(|| format!("source #{source_id} not found"))?;
    let removed = db
        .delete_source(source_id)?
        .with_context(|| format!("source #{source_id} not found"))?;
    if let Some(wp) = src.work_path {
        let p = PathBuf::from(wp);
        // Hanya hapus cache turunan di dalam folder cache case; jangan pernah
        // menghapus path evidence asli.
        if p.starts_with(cache_root(case)) {
            match std::fs::remove_file(&p) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {}
            }
        }
    }
    Ok(removed)
}

/// Buka `Image` dan buat `View` untuk sebuah volume dari DB.
pub fn open_view_from_records<'a>(img: &'a Image, vol: &VolumeRec) -> View<'a> {
    view_for_volume(img, vol.offset as u64, vol.length as u64, vol.segments())
}

/// Buka view volume; kalau volume punya `luks_json`, lapisi dekripsi memakai
/// konteks kunci yang diberikan (harus ada untuk volume LUKS).
pub fn open_view_with_key<'a>(
    img: &'a Image,
    vol: &VolumeRec,
    key: Option<&Arc<CryptCtx>>,
) -> Result<View<'a>> {
    let base = open_view_from_records(img, vol);
    match vol.luks_meta() {
        Some(meta) => {
            let ctx = key
                .cloned()
                .context("LUKS volume is locked (passphrase/unlock required)")?;
            luks::data_view(&base, &meta, ctx)
        }
        None => Ok(base),
    }
}

/// Turunkan konteks kunci LUKS untuk satu volume dari passphrase (tanpa DB).
pub fn unlock_ctx_for_volume(
    src: &SourceRec,
    vol: &VolumeRec,
    passphrase: &str,
) -> Result<Arc<CryptCtx>> {
    let img = Image::open(&src.path)
        .with_context(|| format!("cannot open source {}", src.path))?;
    let container = open_view_from_records(&img, vol);
    let u = luks::unlock(&container, passphrase)?;
    Ok(u.ctx)
}

/// Coba unlock semua volume LUKS di case dengan satu passphrase (CLI).
pub fn collect_keys(db: &Db, passphrase: Option<&str>) -> HashMap<i64, Arc<CryptCtx>> {
    let mut map = HashMap::new();
    let Some(pass) = passphrase.filter(|p| !p.is_empty()) else {
        return map;
    };
    let Ok(sources) = db.sources() else {
        return map;
    };
    for s in sources {
        let Ok(vols) = db.volumes(s.id) else { continue };
        for vol in vols {
            if vol.luks_meta().is_some() {
                if let Ok(ctx) = unlock_ctx_for_volume(&s, &vol, pass) {
                    map.insert(vol.id, ctx);
                }
            }
        }
    }
    map
}

/// Unlock volume LUKS: buka header, verifikasi passphrase, update DB ke fs
/// dalam, kosongkan node lama, lalu index ulang + FTS.
pub fn unlock_volume(db: &mut Db, volume_id: i64, passphrase: &str) -> Result<UnlockSummary> {
    let vol = db
        .volume_by_id(volume_id)?
        .with_context(|| format!("volume #{volume_id} does not exist"))?;
    let src = db
        .source_by_id(vol.source_id)?
        .context("source volume not found")?;
    let meta = vol.luks_meta().context("this volume is not a LUKS container")?;
    let img = Image::open(&src.path)
        .with_context(|| format!("cannot open source {}", src.path))?;
    let container = open_view_from_records(&img, &vol);
    let u = luks::unlock(&container, passphrase)?;
    let data_view = luks::data_view(&container, &u.header.meta, u.ctx.clone())?;
    let info = fsprobe::probe_view(&data_view, 0)?;
    let fs_type = info.kind.as_str().to_string();
    if fs_type == "luks" || fs_type == "unknown" {
        bail!("unrecognized filesystem inside LUKS (fs={fs_type})");
    }
    let label = info.label.clone();
    let uuid = info.uuid.clone();
    let _ = meta;

    let mut logs = Vec::new();
    logs.push(format!(
        "luks   : volume #{} unlocked (LUKS{} {} {})",
        volume_id, u.header.meta.version, u.header.meta.cipher, u.header.meta.mode
    ));
    logs.push(format!("volume : #{} fs={}", volume_id, fs_type));

    db.clear_volume_nodes(volume_id)?;
    db.set_volume_fs(volume_id, &fs_type, label.as_deref(), uuid.as_deref())?;
    let vol_rec = db
        .volume_by_id(volume_id)?
        .context("volume missing after update")?;

    let mut work_path = None;
    let stats = index_fs_view(
        db,
        &img,
        &src,
        &vol_rec,
        &data_view,
        false,
        Path::new(""),
        &mut work_path,
        &mut logs,
    )?;
    let entries = stats.map(|s| s.entries).unwrap_or(0);
    Ok(UnlockSummary {
        volume_id,
        fs_type,
        label,
        entries,
        logs,
        ctx: u.ctx,
    })
}

/// Baca maksimal `max` byte pertama dari sebuah node di dalam volume.
/// `key` berisi konteks LUKS kalau volume terenkripsi.
pub fn read_node_head_key(
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    max: usize,
    key: Option<&Arc<CryptCtx>>,
) -> Result<Vec<u8>> {
    let img = Image::open(&src.path)
        .with_context(|| format!("cannot open source {}", src.path))?;
    let view = open_view_with_key(&img, vol, key)?;
    read_node_with_view(&view, src, vol, node, max)
}

/// Baca isi node dari View yang sudah terbuka (plain atau terdekripsi).
pub fn read_node_with_view(
    view: &View<'_>,
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    max: usize,
) -> Result<Vec<u8>> {
    match vol.fs_type.as_str() {
        "ext" => {
            let fs = Ext4::open(view.clone())?;
            fs.read_file_by_ino(node.inode as u32, max)
        }
        "squashfs" => crate::squashfs::read_node(view, node.inode, max),
        "cpio" => crate::cpio::read_node(view, node.inode, max),
        "ntfs" => {
            let fs = crate::ntfs::Ntfs::open(view.clone())?;
            fs.read_file(node.inode, max)
        }
        "fat" => {
            let fs = crate::fat::Fat::open(view.clone())?;
            fs.read_file(node.inode, node.size.max(0) as u64, max)
        }
        "exfat" => {
            let fs = crate::exfat::Exfat::open(view.clone())?;
            fs.read_file(node.inode, node.size.max(0) as u64, max)
        }
        other => {
            if vol.luks_meta().is_some() {
                bail!("fs `{other}` inside LUKS is not readable yet (needs native reader)");
            }
            icat_head(src.work(), vol.offset as u64 / 512, node.inode, max)
        }
    }
}

/// Export summary for one file or recursive folder download.
#[derive(Debug, Clone, Default)]
pub struct ExportSummary {
    pub files: u64,
    pub bytes: u64,
    pub target: String,
}

fn safe_component(s: &str) -> Result<String> {
    if s.is_empty() || s == "." || s == ".." || s.contains('/') || s.contains('\\') || s.contains('\0') {
        bail!("unsafe path component `{s}`");
    }
    Ok(s.to_string())
}

/// Export one file or a folder (recursively) from a volume to `dest_dir` on
/// the host. Writes nothing into evidence; validates path traversal and
/// confirms overwrite explicitly.
pub fn export_node(
    db: &Db,
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    dest_dir: &Path,
    overwrite: bool,
    key: Option<&Arc<CryptCtx>>,
    progress: &mut dyn FnMut(u64, u64, &str),
) -> Result<ExportSummary> {
    if !dest_dir.is_dir() {
        bail!("destination is not a directory: {}", dest_dir.display());
    }
    let dest_root = crate::paths::clean_canonical(
        std::fs::canonicalize(dest_dir)
            .with_context(|| format!("cannot access destination {}", dest_dir.display()))?,
    );
    let is_dir = node.kind == crate::db::KIND_DIR;
    let mut jobs: Vec<(NodeRec, PathBuf)> = Vec::new();
    let mut dirs_to_create: Vec<PathBuf> = Vec::new();
    let target: PathBuf;
    if is_dir {
        let name = safe_component(&node.name)?;
        target = dest_root.join(&name);
        dirs_to_create.push(target.clone());
        let prefix = if node.path == "/" {
            "/".to_string()
        } else {
            format!("{}/", node.path.trim_end_matches('/'))
        };
        for n in db.nodes_for_volume(vol.id)? {
            if n.id == node.id || n.deleted || n.kind != crate::db::KIND_FILE {
                continue;
            }
            let Some(rel) = n.path.strip_prefix(&prefix) else {
                continue;
            };
            let comps: Vec<&str> = rel.split('/').filter(|c| !c.is_empty()).collect();
            if comps.is_empty() {
                continue;
            }
            let mut out = target.clone();
            for c in &comps {
                out.push(safe_component(c)?);
            }
            if let Some(par) = out.parent() {
                if !dirs_to_create.iter().any(|d| d == par) {
                    dirs_to_create.push(par.to_path_buf());
                }
            }
            jobs.push((n, out));
        }
    } else {
        if node.kind == crate::db::KIND_LINK {
            bail!("symlinks cannot be downloaded");
        }
        let name = if node.name.is_empty() {
            node.path.rsplit('/').next().unwrap_or("file").to_string()
        } else {
            node.name.clone()
        };
        let name = safe_component(&name)?;
        target = dest_root.join(name);
        jobs.push((node.clone(), target.clone()));
    }
    if target.exists() && !overwrite {
        bail!(
            "target already exists: {} (confirm overwrite to replace)",
            target.display()
        );
    }
    if !overwrite {
        for (_, p) in &jobs {
            if p.exists() {
                bail!(
                    "target already exists: {} (confirm overwrite to replace)",
                    p.display()
                );
            }
        }
    }
    for d in &dirs_to_create {
        std::fs::create_dir_all(d)?;
    }
    let img = Image::open(&src.path)
        .with_context(|| format!("cannot open source {}", src.path))?;
    let view = open_view_with_key(&img, vol, key)?;
    let total = jobs.len() as u64;
    let mut files = 0u64;
    let mut bytes = 0u64;
    for (i, (n, out)) in jobs.iter().enumerate() {
        progress(i as u64, total, &n.path);
        let size = n.size.max(0) as usize;
        let data = read_node_with_view(&view, src, vol, n, size)?;
        if let Some(par) = out.parent() {
            std::fs::create_dir_all(par)?;
        }
        std::fs::write(out, &data)
            .with_context(|| format!("cannot write {}", out.display()))?;
        files += 1;
        bytes += data.len() as u64;
    }
    progress(total, total, "done");
    Ok(ExportSummary {
        files,
        bytes,
        target: target.to_string_lossy().to_string(),
    })
}

/// Versi lama tanpa kunci (untuk volume non-LUKS).
pub fn read_node_head(
    src: &SourceRec,
    vol: &VolumeRec,
    node: &NodeRec,
    max: usize,
) -> Result<Vec<u8>> {
    read_node_head_key(src, vol, node, max, None)
}

/// Fallback TSK: baca head file lewat `icat` (proses dimatikan setelah cukup).
pub fn icat_head(work_path: &str, sector_offset: u64, inode: i64, max: usize) -> Result<Vec<u8>> {
    let mut child = Command::new("icat")
        .arg("-o")
        .arg(sector_offset.to_string())
        .arg(work_path)
        .arg(inode.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to run `icat`")?;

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
