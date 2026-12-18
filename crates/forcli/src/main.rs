use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use forcore::db::{Db, NodeRec, SourceRec, VolumeRec, KIND_DIR, KIND_LINK};
use forcore::index::{index_volume, IndexOpts};
use forcore::scan::{scan, ScanOpts};
use forcore::{fsprobe, partition, Image};

#[derive(Parser)]
#[command(name = "forlite", version, about = "Autopsy-replacement ringan: buka evidence, langsung lihat isinya.")]
struct Cli {
    /// Path file case (.db). Default: ~/.local/share/forlite/case.db
    #[arg(long, global = true, env = "FORLITE_CASE")]
    case: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Tambah data source (image) ke case dan index filesystem-nya.
    Add {
        image: PathBuf,
        /// Deteksi saja, jangan index.
        #[arg(long)]
        no_index: bool,
    },
    /// Lihat isi satu direktori.
    Ls {
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value = "/")]
        path: String,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Tampilkan hanya file yang sudah dihapus.
        #[arg(long)]
        deleted: bool,
    },
    /// Cetak isi file dari dalam image.
    Cat {
        path: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value_t = 8192)]
        limit: usize,
    },
    /// Cari nama/path file (substring).
    Find {
        needle: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Scan byte mentah di seluruh image (native, paralel).
    Grep {
        patterns: Vec<String>,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 0)]
        threads: usize,
        #[arg(long, default_value_t = 100)]
        max: usize,
        /// Tambahkan pola khas CTF: flag{, CTF{, HTB{, picoCTF{
        #[arg(long)]
        ctf: bool,
    },
    /// Ringkasan case: source, volume, jumlah entry.
    Info,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let case = cli.case.unwrap_or_else(default_case);
    let mut db = Db::open(&case)?;

    match cli.cmd {
        Cmd::Add { image, no_index } => cmd_add(&mut db, &image, no_index),
        Cmd::Ls {
            source,
            path,
            limit,
            deleted,
        } => cmd_ls(&db, source, &path, limit, deleted),
        Cmd::Cat {
            path,
            source,
            limit,
        } => cmd_cat(&db, source, &path, limit),
        Cmd::Find {
            needle,
            source,
            all,
            limit,
        } => cmd_find(&db, source, all, &needle, limit),
        Cmd::Grep {
            patterns,
            source,
            all,
            threads,
            max,
            ctf,
        } => cmd_grep(&db, source, all, patterns, threads, max, ctf),
        Cmd::Info => cmd_info(&db),
    }
}

fn default_case() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("forlite").join("case.db")
}

fn cmd_add(db: &mut Db, image: &PathBuf, no_index: bool) -> Result<()> {
    let img = Image::open(image)?;
    println!(
        "source : {} ({} {:.1} MB)",
        img.path.display(),
        img.format.as_str(),
        img.size as f64 / (1024.0 * 1024.0)
    );

    let source_id = db.add_source(
        &img.path.to_string_lossy(),
        img.format.as_str(),
        img.size as i64,
    )?;
    db.set_source_state(source_id, "indexing", None)?;

    let vols = partition::detect(&img)?;
    if vols.is_empty() {
        bail!("tidak ada volume yang terdeteksi");
    }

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
        println!(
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
        );

        if no_index {
            continue;
        }
        if !info.kind.tsk_indexable() {
            println!("         -> dilewati: fs {} belum didukung indexer", info.kind.as_str());
            continue;
        }
        if !img.format.tsk_readable() {
            println!("         -> dilewati: format {} belum didukung", img.format.as_str());
            continue;
        }

        let opts = IndexOpts {
            sector_offset: v.offset / 512,
            fs_type: None,
        };
        match index_volume(db, vol_id, &img.path, &opts) {
            Ok(s) => {
                let eps = if s.elapsed_ms > 0 {
                    s.entries as f64 / (s.elapsed_ms as f64 / 1000.0)
                } else {
                    0.0
                };
                println!(
                    "index  : {} entry ({} dir, {} file, {} deleted) dalam {} ms  [{:.0} entry/s]",
                    s.entries, s.dirs, s.files, s.deleted, s.elapsed_ms, eps
                );
            }
            Err(e) => {
                println!("index  : GAGAL: {e:#}");
            }
        }
    }

    db.set_source_state(source_id, "ready", None)?;
    println!("selesai. case: {}", db_path_hint());
    Ok(())
}

fn db_path_hint() -> String {
    std::env::var("FORLITE_CASE").unwrap_or_else(|_| default_case().display().to_string())
}

fn pick_source(db: &Db, source: Option<i64>) -> Result<(SourceRec, Vec<VolumeRec>)> {
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case masih kosong. Jalankan `forlite add <image>` dulu.");
    }
    let src = match source {
        Some(id) => sources
            .into_iter()
            .find(|s| s.id == id)
            .with_context(|| format!("source #{id} tidak ada"))?,
        None => {
            if sources.len() > 1 {
                let list: Vec<String> = sources
                    .iter()
                    .map(|s| format!("  #{} {}", s.id, s.path))
                    .collect();
                bail!(
                    "case punya {} source, pilih dengan --source <id>:\n{}",
                    sources.len(),
                    list.join("\n")
                );
            }
            sources.into_iter().next().unwrap()
        }
    };
    let vols = db.volumes(src.id)?;
    Ok((src, vols))
}

fn first_indexed_volume(vols: &[VolumeRec]) -> Result<&VolumeRec> {
    vols.iter()
        .find(|v| {
            fsprobe::FsKind::Unknown.as_str() != v.fs_type
                && matches!(v.fs_type.as_str(), "ext" | "ntfs" | "fat")
        })
        .or_else(|| vols.first())
        .context("source tidak punya volume")
}

fn mode_string(kind: u8, mode: u32) -> String {
    let t = match kind {
        KIND_DIR => 'd',
        KIND_LINK => 'l',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(t);
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (i, (bit, ch)) in bits.iter().enumerate() {
        s.push(if mode & bit != 0 { *ch } else { '-' });
        if i == 2 && mode & 0o4000 != 0 {
            s.pop();
            s.push('s');
        }
        if i == 5 && mode & 0o2000 != 0 {
            s.pop();
            s.push('s');
        }
        if i == 8 && mode & 0o1000 != 0 {
            s.pop();
            s.push('t');
        }
    }
    s
}

fn human_size(n: i64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}{}", U[i])
    } else {
        format!("{v:.1}{}", U[i])
    }
}

fn print_nodes(nodes: &[NodeRec]) {
    if nodes.is_empty() {
        println!("(kosong)");
        return;
    }
    for n in nodes {
        let m = mode_string(n.kind, n.mode);
        let del = if n.deleted { " [deleted]" } else { "" };
        println!(
            "{} {:>9} {:>6}:{:<6} {}{}",
            m,
            human_size(n.size),
            n.uid,
            n.gid,
            n.name,
            del
        );
    }
}

fn cmd_ls(
    db: &Db,
    source: Option<i64>,
    path: &str,
    limit: usize,
    deleted: bool,
) -> Result<()> {
    let (src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    println!(
        "source #{} {}  |  volume #{} {}",
        src.id,
        src.path,
        vol.idx,
        vol.fs_type
    );
    let nodes = db.list_dir(vol.id, path, limit, if deleted { Some(true) } else { None })?;
    print_nodes(&nodes);
    Ok(())
}

fn cmd_cat(db: &Db, source: Option<i64>, path: &str, limit: usize) -> Result<()> {
    let (src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    let node = db
        .find_path(vol.id, path)?
        .with_context(|| format!("path {path} tidak ada di volume ini"))?;
    if node.kind == KIND_DIR {
        bail!("{path} adalah direktori");
    }

    let out = std::process::Command::new("icat")
        .arg("-o")
        .arg((vol.offset / 512).to_string())
        .arg(&src.path)
        .arg(node.inode.to_string())
        .output()
        .context("gagal menjalankan `icat`")?;
    if !out.status.success() {
        bail!("icat gagal: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let n = out.stdout.len().min(limit);
    println!(
        "--- {} ({} byte, mode {}, source #{}) ---",
        node.path,
        node.size,
        mode_string(node.kind, node.mode),
        src.id
    );
    print!("{}", String::from_utf8_lossy(&out.stdout[..n]));
    if out.stdout.len() > n {
        println!("\n... [dipotong di {n} byte]");
    }
    Ok(())
}

fn cmd_find(db: &Db, source: Option<i64>, all: bool, needle: &str, limit: usize) -> Result<()> {
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case masih kosong");
    }
    let targets: Vec<SourceRec> = if all {
        sources
    } else {
        vec![pick_source(db, source)?.0]
    };

    for src in targets {
        for vol in db.volumes(src.id)? {
            let hits = db.search_paths(vol.id, needle, limit)?;
            for h in hits {
                let del = if h.deleted { " [deleted]" } else { "" };
                println!(
                    "{}:{}{}  ({})",
                    src.id,
                    h.path,
                    del,
                    human_size(h.size)
                );
            }
        }
    }
    Ok(())
}

fn cmd_grep(
    db: &Db,
    source: Option<i64>,
    all: bool,
    mut patterns: Vec<String>,
    threads: usize,
    max: usize,
    ctf: bool,
) -> Result<()> {
    if ctf {
        patterns.extend(
            ["flag{", "CTF{", "HTB{", "picoCTF{"]
                .iter()
                .map(|s| s.to_string()),
        );
    }
    if patterns.is_empty() {
        bail!("beri minimal satu pola, atau pakai --ctf");
    }
    let pats: Vec<Vec<u8>> = patterns.iter().map(|p| p.as_bytes().to_vec()).collect();

    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case masih kosong");
    }
    let targets: Vec<SourceRec> = if all {
        sources
    } else {
        vec![pick_source(db, source)?.0]
    };

    for src in targets {
        println!("\n== source #{} {} ==", src.id, src.path);
        let opts = ScanOpts {
            threads,
            max_hits: max,
            ..Default::default()
        };
        let r = scan(std::path::Path::new(&src.path), &pats, &opts)?;
        println!(
            "scan   : {:.1} MB dalam {} ms  [{:.0} MB/s, {} thread]",
            r.bytes as f64 / (1024.0 * 1024.0),
            r.elapsed_ms,
            r.mb_per_s(),
            if threads == 0 {
                std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)
            } else {
                threads
            }
        );
        for h in &r.hits {
            println!(
                "  0x{:x}  {}  |{}|",
                h.offset, patterns[h.pattern], h.context
            );
        }
        if r.hits.is_empty() {
            println!("  (tidak ada match)");
        }
        if r.truncated {
            println!("  ... [hasil dipotong, naikkan --max]");
        }
    }
    Ok(())
}

fn cmd_info(db: &Db) -> Result<()> {
    let sources = db.sources()?;
    println!("case: {}", db_path_hint());
    if sources.is_empty() {
        println!("(belum ada source)");
        return Ok(());
    }
    for s in sources {
        println!(
            "\n#{} {} [{}] state={} {:.1} MB",
            s.id,
            s.path,
            s.format,
            s.state,
            s.size as f64 / (1024.0 * 1024.0)
        );
        for v in db.volumes(s.id)? {
            let st = db.stats(v.id)?;
            println!(
                "   vol {} offset={} fs={}{} -> {} entry ({} dir, {} file, {} deleted, {})",
                v.idx,
                v.offset,
                v.fs_type,
                v.label
                    .as_ref()
                    .map(|l| format!(" [{l}]"))
                    .unwrap_or_default(),
                st.total,
                st.dirs,
                st.files,
                st.deleted,
                human_size(st.bytes)
            );
        }
    }
    Ok(())
}
