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
    about = "Lightweight Autopsy replacement: open evidence and inspect its contents immediately."
)]
struct Cli {
    /// Case file path (.db). Default: ~/.local/share/forlite/case.db
    #[arg(long, global = true, env = "FORLITE_CASE")]
    case: Option<PathBuf>,

    /// LUKS passphrase (kept in memory only; never written to DB/log).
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
    /// Add a data source (image) to the case and index its filesystem.
    Add {
        image: PathBuf,
        /// Detect only, do not index.
        #[arg(long)]
        no_index: bool,
    },
    /// List the contents of one directory.
    Ls {
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value = "/")]
        path: String,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Show only deleted files.
        #[arg(long)]
        deleted: bool,
    },
    /// Print a file's contents from inside the image.
    Cat {
        path: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value_t = 8192)]
        limit: usize,
    },
    /// Search file names/paths (substring).
    Find {
        needle: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Scan raw bytes across the image (native, parallel).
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
        /// Add typical CTF patterns: flag{, CTF{, HTB{, picoCTF{
        #[arg(long)]
        ctf: bool,
    },
    /// Search file contents via the FTS5 text index (across sources).
    Search {
        query: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// File timeline by mtime.
    Timeline {
        /// Start time: unix seconds or YYYY-MM-DD [HH:MM:SS] (UTC).
        #[arg(long)]
        from: Option<String>,
        /// End time: unix seconds or YYYY-MM-DD [HH:MM:SS] (UTC).
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        source: Option<i64>,
        /// Include directories.
        #[arg(long)]
        dirs: bool,
        /// Include deleted files.
        #[arg(long)]
        deleted: bool,
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Tag a file (or remove the tag with --remove).
    Tag {
        path: String,
        label: String,
        #[arg(long)]
        source: Option<i64>,
        #[arg(long)]
        remove: bool,
    },
    /// List tags (optional label filter).
    Tags { label: Option<String> },
    /// Unlock LUKS volumes with a passphrase and re-index their contents.
    Unlock {
        /// LUKS volume ID (default: all locked LUKS volumes, optional source filter).
        #[arg(long)]
        volume: Option<i64>,
        #[arg(long)]
        source: Option<i64>,
    },
    /// CTF triage: find flags in file contents, names, deleted files, and volume bytes.
    Triage {
        #[arg(long)]
        source: Option<i64>,
        /// Skip the logical volume byte scan (files/names only).
        #[arg(long)]
        quick: bool,
        /// Output raw JSON.
        #[arg(long)]
        json: bool,
    },
    /// Build a case report (Markdown/HTML/JSON) with summary + triage.
    Report {
        /// Format: md (default), html, or json.
        #[arg(long, default_value = "md")]
        format: String,
        /// Write to a file (default: stdout).
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        source: Option<i64>,
        /// Quick triage (no volume byte scan).
        #[arg(long)]
        quick: bool,
    },
    /// Carve files (jpg/png/pdf/zip) from raw image bytes by signature.
    Carve {
        image: PathBuf,
        /// Output directory for carved files.
        #[arg(long)]
        out: PathBuf,
        /// Maximum number of files to carve.
        #[arg(long, default_value_t = 5000)]
        max_files: usize,
        /// Maximum size of one carved file in bytes.
        #[arg(long, default_value_t = 64 * 1024 * 1024)]
        max_size: usize,
    },
    /// Case summary: sources, volumes, entry counts.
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
        Cmd::Carve {
            image,
            out,
            max_files,
            max_size,
        } => cmd_carve(&image, &out, max_files, max_size),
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
            "{} LUKS volume(s) unlocked (key in memory only; pass --passphrase to later commands)",
            s.unlocked.len()
        );
    }
    println!("done. case: {}", case.display());
    Ok(())
}

fn pick_source(db: &Db, source: Option<i64>) -> Result<(SourceRec, Vec<VolumeRec>)> {
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case is empty. Run `forlite add <image>` first.");
    }
    let src = match source {
        Some(id) => sources
            .into_iter()
            .find(|s| s.id == id)
            .with_context(|| format!("source #{id} does not exist"))?,
        None => {
            if sources.len() > 1 {
                let list: Vec<String> = sources
                    .iter()
                    .map(|s| format!("  #{} {}", s.id, s.path))
                    .collect();
                bail!(
                    "case has {} sources, choose one with --source <id>:\n{}",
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
                    "ext" | "ntfs" | "fat" | "exfat" | "squashfs" | "cpio"
                )
        })
        .or_else(|| vols.first())
        .context("source has no volumes")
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
        println!("(empty)");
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
        .with_context(|| format!("path {path} does not exist in this volume"))?;
    if node.kind == KIND_DIR {
        bail!("{path} is a directory");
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
        println!("\n... [truncated at {n} bytes]");
    }
    Ok(())
}

fn cmd_search(db: &Db, source: Option<i64>, query: &str, limit: usize) -> Result<()> {
    let q = forcore::db::fts_query(query);
    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case is empty");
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
        println!("(no content matches)");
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
        bail!("unknown time format: {s}");
    }
    let y: i64 = dp[0].parse()?;
    let m: i64 = dp[1].parse()?;
    let d: i64 = dp[2].parse()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        bail!("invalid date: {s}");
    }
    let tp: Vec<&str> = time.split(':').collect();
    let (hh, mm, ss) = match tp.as_slice() {
        [h, m, s] => (h.parse::<i64>()?, m.parse::<i64>()?, s.parse::<i64>()?),
        [h, m] => (h.parse::<i64>()?, m.parse::<i64>()?, 0),
        _ => bail!("unknown time-of-day format: {s}"),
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
        bail!("case is empty");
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
        println!("(no entries in that time range)");
    }
    Ok(())
}

fn cmd_tag(db: &Db, source: Option<i64>, path: &str, label: &str, remove: bool) -> Result<()> {
    if label.trim().is_empty() {
        bail!("tag label must not be empty");
    }
    let (_src, vols) = pick_source(db, source)?;
    let vol = first_indexed_volume(&vols)?;
    let node = db
        .find_path(vol.id, path)?
        .with_context(|| format!("path {path} does not exist in this volume"))?;
    if remove {
        let n = db.remove_tag(node.id, label)?;
        if n == 0 {
            println!("tag `{}` not present on {}", label, node.path);
        } else {
            println!("tag `{}` removed from {}", label, node.path);
        }
    } else {
        db.add_tag(node.id, label)?;
        println!("tag `{}` added to {}", label.trim(), node.path);
    }
    Ok(())
}

fn cmd_tags(db: &Db, label: Option<&str>) -> Result<()> {
    let tags = match label {
        Some(l) => db.nodes_by_tag(l, 1000)?,
        None => db.all_tags()?,
    };
    if tags.is_empty() {
        println!("(no tags yet)");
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
        bail!("case is empty");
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
        bail!("give at least one pattern, or use --ctf");
    }
    let pats: Vec<Vec<u8>> = patterns.iter().map(|p| p.as_bytes().to_vec()).collect();

    let sources = db.sources()?;
    if sources.is_empty() {
        bail!("case is empty");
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
            println!("  (no match)");
        }
        if r.truncated {
            println!("  ... [results truncated, raise --max]");
        }
    }
    Ok(())
}

fn cmd_info(db: &Db, case: &Path) -> Result<()> {
    let sources = db.sources()?;
    println!("case: {}", case.display());
    if sources.is_empty() {
        println!("(no sources yet)");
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
                        "locked"
                    } else {
                        "unlocked"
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
        .context("passphrase required: use --passphrase or the FORLITE_PASSPHRASE env var")?;
    let mut targets: Vec<VolumeRec> = Vec::new();
    if let Some(vid) = volume {
        let v = db
            .volume_by_id(vid)?
            .with_context(|| format!("volume #{vid} does not exist"))?;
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
        println!("(no locked LUKS volumes)");
        return Ok(());
    }
    for v in targets {
        match ops::unlock_volume(db, v.id, pass) {
            Ok(u) => {
                for l in &u.logs {
                    println!("{l}");
                }
                println!(
                    "volume #{} (source #{}) unlocked: fs={} ({} entries)",
                    u.volume_id, v.source_id, u.fs_type, u.entries
                );
            }
            Err(e) => {
                if volume.is_some() {
                    return Err(e);
                }
                println!(
                    "volume #{} (source #{}): unlock failed: {e:#}",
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
        rules: None,
};
    let r = triage::run(db, &opts)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    println!(
        "triage : {} volumes scanned, {} skipped; {} files ({}), {} volume bytes, {} ms{}",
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
        println!("(no flags)");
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
    println!("\n== Other findings ({}) ==", r.suspicious.len());
    if r.suspicious.is_empty() {
        println!("(none)");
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
    println!("\n== Deleted files ({}) ==", r.deleted.len());
    if r.deleted.is_empty() {
        println!("(none)");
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
        println!("\n== Notes ==");
        for n in &r.notes {
            println!("  - {n}");
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_carve(image: &Path, out: &Path, max_files: usize, max_size: usize) -> Result<()> {
    let img = forcore::Image::open(image)?;
    let view = forcore::view::View::plain(&img, 0, img.size);
    let opts = forcore::carve::CarveOpts {
        max_files,
        max_file_size: max_size,
        ..Default::default()
    };
    let report = forcore::carve::carve(&view, out, &opts)?;
    println!(
        "carve  : scanned {} bytes, carved {} files ({})",
        report.scanned_bytes,
        report.files.len(),
        human_size(report.total_bytes as i64)
    );
    for f in &report.files {
        println!(
            "  {}  offset=0x{:x}  size={}  -> {}",
            f.kind, f.offset, f.size, f.path
        );
    }
    if report.truncated {
        println!("  (truncated at configured limit)");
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
            rules: None,
},
    )?;
    let rep = report::build(db, tr, case)?;
    let rendered = match format.to_ascii_lowercase().as_str() {
        "md" | "markdown" => report::render_markdown(&rep),
        "html" | "htm" => report::render_html(&rep),
        "json" => report::render_json(&rep)?,
        other => bail!("unknown format `{other}` (use md|html|json)"),
    };
    match out {
        Some(p) => {
            std::fs::write(p, rendered)?;
            println!("report written to {}", p.display());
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
