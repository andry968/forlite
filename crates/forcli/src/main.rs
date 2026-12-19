use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use forcore::db::{Db, NodeRec, SourceRec, VolumeRec, KIND_DIR, KIND_LINK};
use forcore::luks::CryptCtx;
use forcore::scan::{scan, ScanOpts};
use forcore::{fsprobe, ops, report, triage};

#[derive(Parser)]
#[command(
    name = "forlite",
    version,
    about = "Autopsy-replacement ringan: buka evidence, langsung lihat isinya."
)]
struct Cli {
    /// Path file case (.db). Default: ~/.local/share/forlite/case.db
    #[arg(long, global = true, env = "FORLITE_CASE")]
    case: Option<PathBuf>,

    /// Passphrase LUKS (hanya di memori; tidak pernah ditulis ke DB/log).
    #[arg(
        long,
        global = true,
        env = "FORLITE_PASSPHRASE",
        hide_env_values = true
    )]
    passphrase: Option<String>,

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
    /// Cari isi file lewat indeks teks FTS5 (lintas source).
    Search {
        query: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Timeline file berdasarkan mtime.
    Timeline {
        /// Awal waktu: unix detik atau YYYY-MM-DD [HH:MM:SS] (UTC).
        #[arg(long)]
        from: Option<String>,
        /// Akhir waktu: unix detik atau YYYY-MM-DD [HH:MM:SS] (UTC).
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        source: Option<i64>,
        /// Sertakan direktori.
        #[arg(long)]
        dirs: bool,
        /// Sertakan file terhapus.
        #[arg(long)]
        deleted: bool,
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Beri tag pada file (atau hapus dengan --remove).
    Tag {
        path: String,
        label: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long)]
        remove: bool,
    },
    /// Daftar tag (opsional filter label).
    Tags { label: Option<String> },
    /// Buka volume LUKS dengan passphrase lalu index ulang isinya.
    Unlock {
        /// ID volume LUKS (default: semua volume LUKS terkunci, opsional filter source).
        #[arg(long)]
        volume: Option<i64>,
        #[arg(long)]
        source: Option<i64>,
    },
    /// Triage CTF: cari flag di isi file, nama, file terhapus, dan byte volume.
    Triage {
        #[arg(long)]
        source: Option<i64>,
        /// Lewati scan byte logical volume (hanya file/nama).
        #[arg(long)]
        quick: bool,
        /// Keluarkan JSON mentah.
        #[arg(long)]
        json: bool,
    },
    /// Buat laporan case (Markdown/HTML/JSON) berisi ringkasan + triage.
    Report {
        /// Format: md (default), html, atau json.
        #[arg(long, default_value = "md")]
        format: String,
        /// Tulis ke file (default: stdout).
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        source: Option<i64>,
        /// Triage cepat (tanpa scan byte volume).
        #[arg(long)]
        quick: bool,
    },
    /// Ringkasan case: source, volume, jumlah entry.
    Info,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let case = cli.case.unwrap_or_else(default_case);
    let mut db = Db::open(&case)?;

    let passphrase = cli.passphrase;
    match cli.cmd {
        Cmd::Add { image, no_index } => {
            cmd_add(&mut db, &image, no_index, &case, passphrase.as_deref())
        }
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
        } => {
            let keys = ops::collect_keys(&db, passphrase.as_deref());
            cmd_cat(&db, source, &path, limit, &keys)
        }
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
        Cmd::Search {
            query,
            source,
            limit,
        } => cmd_search(&db, source, &query, limit),
        Cmd::Timeline {
            from,
            to,
            source,
            dirs,
            deleted,
            limit,
        } => cmd_timeline(
            &db,
            source,
            from.as_deref(),
            to.as_deref(),
            dirs,
            deleted,
            limit,
        ),
        Cmd::Tag {
            path,
            label,
            source,
            remove,
        } => cmd_tag(&db, source, &path, &label, remove),
        Cmd::Tags { label } => cmd_tags(&db, label.as_deref()),
        Cmd::Unlock { volume, source } => {
            cmd_unlock(&mut db, passphrase.as_deref(), source, volume)
        }
        Cmd::Triage {
            source,
            quick,
            json,
        } => cmd_triage(&db, passphrase.as_deref(), source, quick, json),
        Cmd::Report {
            format,
            out,
            source,
            quick,
        } => cmd_report(
            &db,
            &case,
            passphrase.as_deref(),
            source,
            quick,
            &format,
            out.as_deref(),
        ),
        Cmd::Info => cmd_info(&db, &case),
    }
}

fn default_case() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("forlite").join("case.db")
}

fn cmd_add(
    db: &mut Db,
    image: &PathBuf,
    no_index: bool,
    case: &Path,
    passphrase: Option<&str>,
) -> Result<()> {
    let _ = no_index;
    let opts = ops::AddOpts {
        passphrase: passphrase.filter(|p| !p.is_empty()).map(|p| p.to_string()),
    };
    let s = ops::add_source_opts(db, image, case, &opts)?;
    for l in &s.logs {
        println!("{l}");
    }
    if !s.unlocked.is_empty() {
        println!(
            "{} volume LUKS terbuka (kunci hanya di memori; sertakan --passphrase untuk perintah berikutnya)",
            s.unlocked.len()
        );
    }
    println!("selesai. case: {}", case.display());
    Ok(())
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
                && matches!(
                    v.fs_type.as_str(),
                    "ext" | "ntfs" | "fat" | "squashfs" | "cpio"
                )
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

fn cmd_ls(db: &Db, source: Option<i64>, path: &str, limit: usize, deleted: bool) -> Result<()> {
    let (src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    println!(
        "source #{} {}  |  volume #{} {}",
        src.id, src.path, vol.idx, vol.fs_type
    );
    let nodes = db.list_dir(vol.id, path, limit, if deleted { Some(true) } else { None })?;
    print_nodes(&nodes);
    Ok(())
}

fn cmd_cat(
    db: &Db,
    source: Option<i64>,
    path: &str,
    limit: usize,
    keys: &HashMap<i64, Arc<CryptCtx>>,
) -> Result<()> {
    let (src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    let node = db
        .find_path(vol.id, path)?
        .with_context(|| format!("path {path} tidak ada di volume ini"))?;
    if node.kind == KIND_DIR {
        bail!("{path} adalah direktori");
    }

    let out = ops::read_node_head_key(&src, vol, &node, limit, keys.get(&vol.id))?;
    let n = out.len().min(limit);
    println!(
        "--- {} ({} byte, mode {}, source #{}) ---",
        node.path,
        node.size,
        mode_string(node.kind, node.mode),
        src.id
    );
    print!("{}", String::from_utf8_lossy(&out[..n]));
    if (node.size as usize) > n {
        println!("\n... [dipotong di {n} byte]");
    }
    Ok(())
}

fn cmd_search(db: &Db, source: Option<i64>, query: &str, limit: usize) -> Result<()> {
    let q = forcore::db::fts_query(query);
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case masih kosong");
    }
    let targets: Vec<SourceRec> = match source {
        Some(id) => sources.into_iter().filter(|s| s.id == id).collect(),
        None => sources,
    };
    let mut total = 0usize;
    for src in targets {
        for vol in db.volumes(src.id)? {
            if db.fts_count(vol.id)? == 0 {
                continue;
            }
            for h in db.search_content(Some(vol.id), &q, limit)? {
                total += 1;
                let del = if h.node.deleted { " [deleted]" } else { "" };
                println!(
                    "{}:{}{}  ({})",
                    src.id,
                    h.node.path,
                    del,
                    human_size(h.node.size)
                );
                println!("    {}", h.snippet.replace('\n', " "));
            }
        }
    }
    if total == 0 {
        println!("(tidak ada match isi)");
    }
    Ok(())
}

/// Parse waktu: unix detik atau YYYY-MM-DD [HH:MM:SS] (UTC).
fn parse_time(s: &str) -> Result<i64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<i64>() {
        return Ok(n);
    }
    let (date, time) = match s.split_once(|c: char| c == ' ' || c == 'T') {
        Some((d, t)) => (d, t),
        None => (s, "00:00:00"),
    };
    let dp: Vec<&str> = date.split('-').collect();
    if dp.len() != 3 {
        bail!("format waktu tidak dikenal: {s}");
    }
    let y: i64 = dp[0].parse()?;
    let m: i64 = dp[1].parse()?;
    let d: i64 = dp[2].parse()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        bail!("tanggal tidak valid: {s}");
    }
    let tp: Vec<&str> = time.split(':').collect();
    let (hh, mm, ss) = match tp.as_slice() {
        [h, m, s] => (h.parse::<i64>()?, m.parse::<i64>()?, s.parse::<i64>()?),
        [h, m] => (h.parse::<i64>()?, m.parse::<i64>()?, 0),
        _ => bail!("format jam tidak dikenal: {s}"),
    };
    // days_from_civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Ok(days * 86400 + hh * 3600 + mm * 60 + ss)
}

fn fmt_time(ts: i64) -> String {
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
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn cmd_timeline(
    db: &Db,
    source: Option<i64>,
    from: Option<&str>,
    to: Option<&str>,
    dirs: bool,
    deleted: bool,
    limit: usize,
) -> Result<()> {
    let from_ts = match from {
        Some(s) => parse_time(s)?,
        None => 0,
    };
    let to_ts = match to {
        Some(s) => {
            parse_time(s)?
                + if s.chars().all(|c| c.is_ascii_digit()) {
                    0
                } else {
                    86399
                }
        }
        None => i64::MAX / 2,
    };
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case masih kosong");
    }
    let targets: Vec<SourceRec> = match source {
        Some(id) => sources.into_iter().filter(|s| s.id == id).collect(),
        None => sources,
    };
    let mut printed = 0usize;
    for src in targets {
        for vol in db.volumes(src.id)? {
            for r in db.timeline(Some(vol.id), from_ts, to_ts, dirs, deleted, limit)? {
                if printed >= limit {
                    break;
                }
                printed += 1;
                let t = if r.kind == KIND_DIR { 'd' } else { '-' };
                let del = if r.deleted { " [deleted]" } else { "" };
                println!(
                    "{} {} {} src{}:{}{}  ({})",
                    fmt_time(r.mtime),
                    t,
                    mode_string(r.kind, r.mode),
                    src.id,
                    r.path,
                    del,
                    human_size(r.size)
                );
            }
        }
    }
    if printed == 0 {
        println!("(tidak ada entri pada rentang waktu itu)");
    }
    Ok(())
}

fn cmd_tag(db: &Db, source: Option<i64>, path: &str, label: &str, remove: bool) -> Result<()> {
    if label.trim().is_empty() {
        bail!("label tag tidak boleh kosong");
    }
    let (_src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    let node = db
        .find_path(vol.id, path)?
        .with_context(|| format!("path {path} tidak ada di volume ini"))?;
    if remove {
        let n = db.remove_tag(node.id, label)?;
        if n == 0 {
            println!("tag `{}` tidak ada di {}", label, node.path);
        } else {
            println!("tag `{}` dihapus dari {}", label, node.path);
        }
    } else {
        db.add_tag(node.id, label)?;
        println!("tag `{}` ditambahkan ke {}", label.trim(), node.path);
    }
    Ok(())
}

fn cmd_tags(db: &Db, label: Option<&str>) -> Result<()> {
    let tags = match label {
        Some(l) => db.nodes_by_tag(l, 1000)?,
        None => db.all_tags()?,
    };
    if tags.is_empty() {
        println!("(belum ada tag)");
        return Ok(());
    }
    for t in tags {
        let del = if t.deleted { " [deleted]" } else { "" };
        println!(
            "[{}] src{}:{}{}  (node #{})",
            t.label, t.source_id, t.path, del, t.node_id
        );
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
                println!("{}:{}{}  ({})", src.id, h.path, del, human_size(h.size));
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
        let r = scan(Path::new(src.work()), &pats, &opts)?;
        println!(
            "scan   : {:.1} MB dalam {} ms  [{:.0} MB/s, {} thread]",
            r.bytes as f64 / (1024.0 * 1024.0),
            r.elapsed_ms,
            r.mb_per_s(),
            if threads == 0 {
                std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(0)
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

fn cmd_info(db: &Db, case: &Path) -> Result<()> {
    let sources = db.sources()?;
    println!("case: {}", case.display());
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
            let luks = match v.luks_meta() {
                Some(m) => format!(
                    " luks=LUKS{} {}/{} {}",
                    m.version,
                    m.cipher,
                    m.mode,
                    if v.fs_type == "luks" {
                        "terkunci"
                    } else {
                        "terbuka"
                    }
                ),
                None => String::new(),
            };
            println!(
                "   vol {} offset={} fs={}{}{} -> {} entry ({} dir, {} file, {} deleted, {})",
                v.idx,
                v.offset,
                v.fs_type,
                v.label
                    .as_ref()
                    .map(|l| format!(" [{l}]"))
                    .unwrap_or_default(),
                luks,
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

fn cmd_unlock(
    db: &mut Db,
    passphrase: Option<&str>,
    source: Option<i64>,
    volume: Option<i64>,
) -> Result<()> {
    let pass = passphrase
        .filter(|p| !p.is_empty())
        .context("passphrase wajib: pakai --passphrase atau env FORLITE_PASSPHRASE")?;
    let mut targets: Vec<VolumeRec> = Vec::new();
    if let Some(vid) = volume {
        let v = db
            .volume_by_id(vid)?
            .with_context(|| format!("volume #{vid} tidak ada"))?;
        targets.push(v);
    } else {
        for s in db.sources()? {
            if let Some(sid) = source {
                if s.id != sid {
                    continue;
                }
            }
            for v in db.volumes(s.id)? {
                if v.luks_meta().is_some() && v.fs_type == "luks" {
                    targets.push(v);
                }
            }
        }
    }
    if targets.is_empty() {
        println!("(tidak ada volume LUKS terkunci)");
        return Ok(());
    }
    for v in targets {
        match ops::unlock_volume(db, v.id, pass) {
            Ok(u) => {
                for l in &u.logs {
                    println!("{l}");
                }
                println!(
                    "volume #{} (source #{}) terbuka: fs={} ({} entry)",
                    u.volume_id, v.source_id, u.fs_type, u.entries
                );
            }
            Err(e) => {
                if volume.is_some() {
                    return Err(e);
                }
                println!(
                    "volume #{} (source #{}): gagal unlock: {e:#}",
                    v.id, v.source_id
                );
            }
        }
    }
    Ok(())
}

fn cmd_triage(
    db: &Db,
    passphrase: Option<&str>,
    source: Option<i64>,
    quick: bool,
    json: bool,
) -> Result<()> {
    let keys = ops::collect_keys(db, passphrase);
    let opts = triage::TriageOpts {
        source_id: source,
        quick,
        passphrase: passphrase.map(|p| p.to_string()),
        keys,
    };
    let r = triage::run(db, &opts)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    println!(
        "triage : {} volume dipindai, {} dilewati; {} file ({}), {} byte volume, {} ms{}",
        r.stats.volumes_scanned,
        r.stats.volumes_skipped,
        r.stats.files_scanned,
        human_size(r.stats.bytes_file_scanned as i64),
        r.stats.bytes_raw_scanned,
        r.stats.elapsed_ms,
        if r.quick { " [quick]" } else { "" }
    );
    println!();
    println!("== Flag ({}) ==", r.flags.len());
    if r.flags.is_empty() {
        println!("(tidak ada flag)");
    }
    for f in &r.flags {
        let path = f
            .path
            .as_ref()
            .map(|p| {
                format!(
                    "src{}:{}{}",
                    f.source_id,
                    p,
                    if f.deleted { " [deleted]" } else { "" }
                )
            })
            .unwrap_or_else(|| "(byte volume)".into());
        let off = f
            .offset
            .map(|o| format!(" offset=0x{o:x}"))
            .unwrap_or_default();
        let foff = f
            .in_file_offset
            .map(|o| format!(" file_offset=0x{o:x}"))
            .unwrap_or_default();
        println!("  {}  {}{}{}", f.value, path, off, foff);
    }
    println!("\n== Temuan lain ({}) ==", r.suspicious.len());
    if r.suspicious.is_empty() {
        println!("(tidak ada)");
    }
    for n in &r.suspicious {
        println!(
            "  [{}] src{}:{}{}  ({})",
            n.reason,
            n.source_id,
            n.path,
            if n.deleted { " [deleted]" } else { "" },
            human_size(n.size)
        );
    }
    println!("\n== File terhapus ({}) ==", r.deleted.len());
    if r.deleted.is_empty() {
        println!("(tidak ada)");
    }
    for d in &r.deleted {
        println!(
            "  src{}:{}{}  ({}, inode {})",
            d.source_id,
            d.path,
            if d.mtime > 0 {
                format!("  [{}]", fmt_time(d.mtime))
            } else {
                String::new()
            },
            human_size(d.size),
            d.inode
        );
    }
    if !r.notes.is_empty() {
        println!("\n== Catatan ==");
        for n in &r.notes {
            println!("  - {n}");
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_report(
    db: &Db,
    case: &Path,
    passphrase: Option<&str>,
    source: Option<i64>,
    quick: bool,
    format: &str,
    out: Option<&Path>,
) -> Result<()> {
    let keys = ops::collect_keys(db, passphrase);
    let tr = triage::run(
        db,
        &triage::TriageOpts {
            source_id: source,
            quick,
            passphrase: passphrase.map(|p| p.to_string()),
            keys,
        },
    )?;
    let rep = report::build(db, tr, case)?;
    let rendered = match format.to_ascii_lowercase().as_str() {
        "md" | "markdown" => report::render_markdown(&rep),
        "html" | "htm" => report::render_html(&rep),
        "json" => report::render_json(&rep)?,
        other => bail!("format `{other}` tidak dikenal (pakai md|html|json)"),
    };
    match out {
        Some(p) => {
            std::fs::write(p, rendered)?;
            println!("laporan ditulis ke {}", p.display());
        }
        None => {
            print!("{rendered}");
            if !rendered.ends_with('\n') {
                println!();
            }
        }
    }
    Ok(())
}
