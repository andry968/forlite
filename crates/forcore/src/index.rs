//! Indexer: jalankan `fls -r -m /` (Sleuth Kit) dan masukkan hasilnya ke SQLite.
//!
//! Kenapa subprocess TSK dan bukan parser ext4 sendiri di M0: kita butuh angka
//! pembanding dulu. `fls` adalah kode C yang sudah teruji; kalau angka ini sudah
//! cukup, reader native hanya perlu mengalahkannya di jalur baca-per-file.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::db::{Db, KIND_DIR, KIND_FILE, KIND_LINK, KIND_OTHER};

#[derive(Debug, Default)]
pub struct IndexStats {
    pub entries: u64,
    pub dirs: u64,
    pub files: u64,
    pub deleted: u64,
    pub elapsed_ms: u128,
    pub fls_exit: i32,
}

pub struct IndexOpts<'a> {
    /// Offset partisi dalam satuan sektor 512 byte.
    pub sector_offset: u64,
    pub fs_type: Option<&'a str>,
}

/// Indexer ext2/3/4 native: baca superblock, inode, extent/indirect, dan
/// direktori langsung lewat `View` (tanpa `fls`, tanpa cache raw).
pub fn index_ext4(db: &mut Db, volume_id: i64, view: crate::view::View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let fs = crate::ext4::Ext4::open(view)?;
    let mut stats = IndexStats::default();
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        let mut db_err: Option<anyhow::Error> = None;
        fs.walk_each(|e| {
            if db_err.is_some() {
                return;
            }
            stats.entries += 1;
            match e.kind {
                KIND_DIR => stats.dirs += 1,
                KIND_FILE => stats.files += 1,
                _ => {}
            }
            if e.deleted {
                stats.deleted += 1;
            }
            if let Err(err) = stmt.execute(rusqlite::params![
                volume_id,
                e.inode as i64,
                e.parent_path,
                e.path,
                e.name,
                e.kind,
                e.size,
                e.mode,
                e.uid as i64,
                e.gid as i64,
                e.atime,
                e.mtime,
                e.ctime,
                e.crtime,
                e.deleted as i64
            ]) {
                db_err = Some(err.into());
            }
        })?;
        if let Some(err) = db_err {
            return Err(err);
        }
    }
    tx.commit()?;
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}

pub fn index_volume(db: &mut Db, volume_id: i64, image: &Path, opts: &IndexOpts<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let mut cmd = Command::new("fls");
    cmd.arg("-r")
        .arg("-m")
        .arg("/")
        .arg("-o")
        .arg(opts.sector_offset.to_string());
    if let Some(fs) = opts.fs_type {
        cmd.arg("-f").arg(fs);
    }
    cmd.arg(image)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .context("failed to run `fls` — make sure Sleuth Kit is installed in PATH")?;
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");

    let err_handle = std::thread::spawn(move || {
        let mut s = String::new();
        use std::io::Read;
        let mut r = BufReader::new(stderr);
        let _ = r.read_to_string(&mut s);
        s
    });

    let mut stats = IndexStats::default();

    // Satu transaksi untuk seluruh volume: ini yang membuat 500k baris masuk
    // dalam hitungan detik, bukan menit.
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        for line in BufReader::with_capacity(1 << 20, stdout).lines() {
            let line = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            let Some(p) = parse_bodyfile(&line) else {
                continue;
            };
            stats.entries += 1;
            match p.kind {
                KIND_DIR => stats.dirs += 1,
                KIND_FILE => stats.files += 1,
                _ => {}
            }
            if p.deleted {
                stats.deleted += 1;
            }
            stmt.execute(rusqlite::params![
                volume_id,
                p.inode,
                p.parent_path,
                p.path,
                p.name,
                p.kind,
                p.size,
                p.mode,
                p.uid,
                p.gid,
                p.atime,
                p.mtime,
                p.ctime,
                p.crtime,
                p.deleted as i64
            ])?;
        }
    }
    tx.commit()?;

    let status = child.wait()?;
    stats.fls_exit = status.code().unwrap_or(-1);
    let err = err_handle.join().unwrap_or_default();
    if stats.entries == 0 && !status.success() {
        bail!("fls failed: {}", err.trim());
    }
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}

struct Parsed<'a> {
    inode: i64,
    parent_path: &'a str,
    path: &'a str,
    name: &'a str,
    kind: u8,
    size: i64,
    mode: u32,
    uid: i64,
    gid: i64,
    atime: i64,
    mtime: i64,
    ctime: i64,
    crtime: i64,
    deleted: bool,
}

/// Bodyfile: `md5|name|inode|mode|uid|gid|size|atime|mtime|ctime|crtime`
///
/// Nama file boleh mengandung `|`, jadi kita potong dari kanan.
fn parse_bodyfile(line: &str) -> Option<Parsed<'_>> {
    let rest = line.strip_prefix("0|")?;
    let mut it = rest.rsplitn(10, '|');
    let crtime = it.next()?;
    let ctime = it.next()?;
    let mtime = it.next()?;
    let atime = it.next()?;
    let size = it.next()?;
    let gid = it.next()?;
    let uid = it.next()?;
    let mode_s = it.next()?;
    let inode_s = it.next()?;
    let name_raw = it.next()?;

    let inode: i64 = inode_s.trim().parse().ok()?;
    let (kind, mode) = parse_mode(mode_s)?;
    let size: i64 = size.parse().unwrap_or(0);
    let uid: i64 = uid.parse().unwrap_or(0);
    let gid: i64 = gid.parse().unwrap_or(0);
    let atime: i64 = atime.parse().unwrap_or(0);
    let mtime: i64 = mtime.parse().unwrap_or(0);
    let ctime: i64 = ctime.parse().unwrap_or(0);
    let crtime: i64 = crtime.parse().unwrap_or(0);

    let (path, deleted) = match name_raw.strip_suffix(" (deleted)") {
        Some(p) => (p, true),
        None => (name_raw, false),
    };

    let (parent_path, name) = split_parent(path);

    Some(Parsed {
        inode,
        parent_path,
        path,
        name,
        kind,
        size,
        mode,
        uid,
        gid,
        atime,
        mtime,
        ctime,
        crtime,
        deleted,
    })
}

fn split_parent(path: &str) -> (&str, &str) {
    if path == "/" {
        return ("", "/");
    }
    match path.rfind('/') {
        Some(0) => ("/", &path[1..]),
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("/", path),
    }
}

/// `d/drwxr-xr-x` -> (KIND_DIR, 0o755)
fn parse_mode(s: &str) -> Option<(u8, u32)> {
    let b = s.as_bytes();
    if b.len() < 12 {
        return None;
    }
    let kind = match b[0] {
        b'd' => KIND_DIR,
        b'r' => KIND_FILE,
        b'l' => KIND_LINK,
        _ => KIND_OTHER,
    };
    // format: `<type>/<type><9 perm>` contoh `r/rrw-r--r--`
    let p = &b[3..12];
    let mut m: u32 = 0;
    if p[0] == b'r' { m |= 0o400; }
    if p[1] == b'w' { m |= 0o200; }
    if p[2] == b'x' || p[2] == b's' { m |= 0o100; }
    if p[3] == b'r' { m |= 0o040; }
    if p[4] == b'w' { m |= 0o020; }
    if p[5] == b'x' || p[5] == b's' { m |= 0o010; }
    if p[6] == b'r' { m |= 0o004; }
    if p[7] == b'w' { m |= 0o002; }
    if p[8] == b'x' || p[8] == b't' { m |= 0o001; }
    if p[2] == b's' { m |= 0o4000; }
    if p[5] == b's' { m |= 0o2000; }
    if p[8] == b't' { m |= 0o1000; }
    Some((kind, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_regular_file() {
        let line = "0|/etc/passwd|42|r/rrw-r--r--|0|0|1234|1|2|3|4";
        let p = parse_bodyfile(line).unwrap();
        assert_eq!(p.inode, 42);
        assert_eq!(p.path, "/etc/passwd");
        assert_eq!(p.parent_path, "/etc");
        assert_eq!(p.name, "passwd");
        assert_eq!(p.kind, KIND_FILE);
        assert_eq!(p.mode, 0o644);
        assert_eq!(p.size, 1234);
        assert!(!p.deleted);
    }

    #[test]
    fn parses_deleted_and_pipes_in_name() {
        let line = "0|/tmp/a|b.txt (deleted)|7|r/rrwxr-xr-x|0|0|10|0|0|0|0";
        let p = parse_bodyfile(line).unwrap();
        assert_eq!(p.path, "/tmp/a|b.txt");
        assert_eq!(p.deleted, true);
        assert_eq!(p.mode, 0o755);
    }

    #[test]
    fn parses_root() {
        let p = parse_bodyfile("0|/|2|d/drwxr-xr-x|0|0|4096|0|0|0|0").unwrap();
        assert_eq!(p.path, "/");
        assert_eq!(p.parent_path, "");
        assert_eq!(p.kind, KIND_DIR);
    }

    #[test]
    fn parses_setuid() {
        let (_, m) = parse_mode("r/rrwsr-xr-x").unwrap();
        assert_eq!(m, 0o4755);
    }
}
