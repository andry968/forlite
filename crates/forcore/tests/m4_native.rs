//! Test integrasi M4: NTFS native, FAT native, exFAT native, qcow2 native,
//! ekstraksi teks UTF-16, dan carver ringan.
//!
//! Fixture NTFS dan exFAT dibangun langsung di Rust (tanpa tool eksternal),
//! jadi test selalu jalan. Fixture FAT, ext4, dan qcow2 memakai tool sistem
//! dan dilewati kalau tool tidak tersedia.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use forcore::carve::{carve, CarveOpts};
use forcore::db::Db;
use forcore::image::Image;
use forcore::ops;
use forcore::triage::{self, TriageOpts};
use forcore::view::View;

fn which(name: &str, extra: &[&str]) -> Option<PathBuf> {
    for c in std::iter::once(name).chain(extra.iter().copied()) {
        if let Ok(o) = Command::new(c).arg("--version").output() {
            if o.status.success() || !o.stderr.is_empty() {
                return Some(PathBuf::from(c));
            }
        }
    }
    None
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m4_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run(cmd: &mut Command) -> bool {
    match cmd.output() {
        Ok(o) => o.status.success(),
        Err(_) => false,
    }
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

// ---------------- NTFS synthetic fixture ----------------

const NTFS_TIME: u64 = 13_327_372_800 * 10_000_000; // 2023-05-01 UTC

fn ntfs_si() -> Vec<u8> {
    let mut v = vec![0u8; 48];
    for i in 0..4 {
        v[i * 8..i * 8 + 8].copy_from_slice(&NTFS_TIME.to_le_bytes());
    }
    v
}

fn ntfs_attr_res(type_id: u32, name: &str, value: &[u8]) -> Vec<u8> {
    let nb = utf16le(name);
    let n_units = name.encode_utf16().count() as u8;
    let value_off_raw = 24 + nb.len();
    let value_off = (value_off_raw + 7) & !7;
    let len = ((value_off + value.len()) + 7) & !7;
    let mut a = vec![0u8; len];
    a[0..4].copy_from_slice(&type_id.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 0;
    a[9] = n_units;
    let name_off: u16 = if n_units > 0 { 24 } else { 0 };
    a[10..12].copy_from_slice(&name_off.to_le_bytes());
    a[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    a[20..22].copy_from_slice(&(value_off as u16).to_le_bytes());
    if n_units > 0 {
        a[24..24 + nb.len()].copy_from_slice(&nb);
    }
    a[value_off..value_off + value.len()].copy_from_slice(value);
    a
}

fn ntfs_attr_nonres(
    name: &str,
    runs: &[(u64, u64)],
    real_size: u64,
    cluster_size: u64,
) -> Vec<u8> {
    let nb = utf16le(name);
    let n_units = name.encode_utf16().count() as u8;
    let run_off = ((0x40 + nb.len()) + 7) & !7;
    let mut run = Vec::new();
    let mut prev: i64 = 0;
    for &(lcn, len) in runs {
        let delta = lcn as i64 - prev;
        prev = lcn as i64;
        run.push(0x12); // panjang 2 byte, offset 1 byte (signed)
        run.extend_from_slice(&(len as u16).to_le_bytes());
        run.push(delta as i8 as u8);
    }
    run.push(0);
    let alloc = runs.iter().map(|(_, l)| l).sum::<u64>() * cluster_size;
    let len = ((run_off + run.len()) + 7) & !7;
    let mut a = vec![0u8; len];
    a[0..4].copy_from_slice(&0x80u32.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 1; // non-resident
    a[9] = n_units;
    let name_off: u16 = if n_units > 0 { 0x40 } else { 0 };
    a[10..12].copy_from_slice(&name_off.to_le_bytes());
    a[16..24].copy_from_slice(&0u64.to_le_bytes()); // start VCN
    a[24..32].copy_from_slice(&0u64.to_le_bytes()); // last VCN
    a[32..34].copy_from_slice(&(run_off as u16).to_le_bytes());
    a[40..48].copy_from_slice(&alloc.to_le_bytes());
    a[48..56].copy_from_slice(&real_size.to_le_bytes());
    a[56..64].copy_from_slice(&real_size.to_le_bytes());
    if n_units > 0 {
        a[0x40..0x40 + nb.len()].copy_from_slice(&nb);
    }
    a[run_off..run_off + run.len()].copy_from_slice(&run);
    a
}

fn ntfs_filename(parent: u64, name: &str, size: u64) -> Vec<u8> {
    let nb = utf16le(name);
    let mut v = vec![0u8; 66 + nb.len()];
    v[0..8].copy_from_slice(&parent.to_le_bytes());
    for i in 0..4 {
        v[8 + i * 8..16 + i * 8].copy_from_slice(&NTFS_TIME.to_le_bytes());
    }
    let alloc = ((size + 4095) / 4096 * 4096).max(if size > 0 { 4096 } else { 0 });
    v[40..48].copy_from_slice(&alloc.to_le_bytes());
    v[48..56].copy_from_slice(&size.to_le_bytes());
    v[56..60].copy_from_slice(&0x20u32.to_le_bytes());
    v[64] = name.encode_utf16().count() as u8;
    v[65] = 3; // Win32 & DOS
    v[66..].copy_from_slice(&nb);
    v
}

fn ntfs_record(rec_no: u64, flags: u16, attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut r = vec![0u8; 1024];
    r[0..4].copy_from_slice(b"FILE");
    r[4..6].copy_from_slice(&0x30u16.to_le_bytes()); // USA offset
    r[6..8].copy_from_slice(&3u16.to_le_bytes()); // USA count = 1 + 2 sectors
    r[16..18].copy_from_slice(&1u16.to_le_bytes()); // sequence
    r[18..20].copy_from_slice(&1u16.to_le_bytes()); // links
    r[20..22].copy_from_slice(&56u16.to_le_bytes()); // attr offset
    r[22..24].copy_from_slice(&flags.to_le_bytes());
    r[28..32].copy_from_slice(&1024u32.to_le_bytes());
    r[44..48].copy_from_slice(&(rec_no as u32).to_le_bytes());
    let mut pos = 56usize;
    for a in attrs {
        r[pos..pos + a.len()].copy_from_slice(a);
        pos += a.len();
    }
    r[pos..pos + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    pos += 4;
    r[24..28].copy_from_slice(&(((pos + 7) & !7) as u32).to_le_bytes());
    r[40..44].copy_from_slice(&(pos as u32).to_le_bytes());
    // Apply update sequence array.
    r[48..50].copy_from_slice(&0xAAAAu16.to_le_bytes());
    for s in 0..2 {
        let end = (s + 1) * 512;
        r[50 + s * 2] = r[end - 2];
        r[51 + s * 2] = r[end - 1];
        r[end - 2] = 0xAA;
        r[end - 1] = 0xAA;
    }
    r
}

fn make_ntfs_image(path: &Path) {
    let cluster = 4096usize;
    let total_clusters = 64usize;
    let total_bytes = cluster * total_clusters;
    let mut img = vec![0u8; total_bytes];
    {
        let b = &mut img[0..512];
        b[3..11].copy_from_slice(b"NTFS    ");
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = 8; // sectors per cluster
        b[40..48].copy_from_slice(&((total_bytes / 512) as u64).to_le_bytes());
        b[48..56].copy_from_slice(&4u64.to_le_bytes()); // MFT LCN
        b[56..64].copy_from_slice(&2u64.to_le_bytes()); // MFTMirr LCN
        b[64] = 0xF6; // clusters_per_mft_record = -10 -> 1024
        b[68] = 1;
        b[510] = 0x55;
        b[511] = 0xAA;
    }
    let deleted_data: &[u8] = b"flag{ntfs_deleted}\n";
    let hello_data: &[u8] = b"hello ntfs\n";
    let big_len = 5000usize;
    let mut recs: Vec<Vec<u8>> = Vec::new();
    for i in 0..32u64 {
        let (flags, attrs): (u16, Vec<Vec<u8>>) = match i {
            0 => (
                1,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_nonres("", &[(4, 8)], 32 * 1024, cluster as u64),
                ],
            ),
            3 => (1, vec![ntfs_attr_res(0x60, "", &utf16le("NTFSVOL"))]),
            5 => (
                3,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(0x30, "", &ntfs_filename(5, ".", 0)),
                ],
            ),
            16 => (
                1,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(0x30, "", &ntfs_filename(5, "hello.txt", hello_data.len() as u64)),
                    ntfs_attr_res(0x80, "", hello_data),
                ],
            ),
            17 => (
                3,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(0x30, "", &ntfs_filename(5, "sub", 0)),
                    ntfs_attr_res(0x90, "", &[]), // dummy index root, ignored
                ],
            ),
            18 => (
                1,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(0x30, "", &ntfs_filename(17, "big.bin", big_len as u64)),
                    ntfs_attr_nonres("", &[(16, 2)], big_len as u64, cluster as u64),
                ],
            ),
            19 => (
                0, // deleted: IN_USE bit clear
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(
                        0x30,
                        "",
                        &ntfs_filename(5, "deleted.txt", deleted_data.len() as u64),
                    ),
                    ntfs_attr_res(0x80, "", deleted_data),
                ],
            ),
            20 => (
                1,
                vec![
                    ntfs_attr_res(0x10, "", &ntfs_si()),
                    ntfs_attr_res(0x30, "", &ntfs_filename(5, "streams.txt", 6)),
                    ntfs_attr_res(0x80, "", b"normal"),
                    ntfs_attr_res(0x80, "hidden", b"flag{ads_secret}"),
                ],
            ),
            _ => (1, vec![]),
        };
        recs.push(ntfs_record(i, flags, &attrs));
    }
    let mft_off = 4 * cluster;
    for (i, r) in recs.iter().enumerate() {
        img[mft_off + i * 1024..mft_off + (i + 1) * 1024].copy_from_slice(r);
    }
    let mut big = b"flag{ntfs_native}\n".to_vec();
    big.resize(big_len, b'A');
    let off = 16 * cluster;
    img[off..off + big_len].copy_from_slice(&big);
    fs::write(path, &img).unwrap();
}

#[test]
fn ntfs_native_index_read_deleted_ads_fts_triage() {
    let dir = tmpdir("ntfs");
    let img_path = dir.join("ntfs.img");
    make_ntfs_image(&img_path);
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    assert!(
        summary.logs.iter().any(|l| l.contains("ntfs")),
        "logs: {:?}",
        summary.logs
    );
    let src_rec = db.source_by_id(summary.source_id).unwrap().unwrap();
    assert!(src_rec.work_path.is_none(), "NTFS native must not create a raw cache");
    let vols = db.volumes(summary.source_id).unwrap();
    assert_eq!(vols.len(), 1);
    let vol = &vols[0];
    assert_eq!(vol.fs_type, "ntfs");
    assert_eq!(vol.label.as_deref(), Some("NTFSVOL"));

    let hello = db.find_path(vol.id, "/hello.txt").unwrap().expect("hello.txt");
    assert_eq!(ops::read_node_head(&src_rec, vol, &hello, 100).unwrap(), b"hello ntfs\n");
    assert!(!hello.deleted);

    let big = db.find_path(vol.id, "/sub/big.bin").unwrap().expect("big.bin");
    assert_eq!(big.size, 5000);
    let data = ops::read_node_head(&src_rec, vol, &big, 100000).unwrap();
    assert_eq!(data.len(), 5000);
    assert!(data.starts_with(b"flag{ntfs_native}\n"));
    assert!(data[24..].iter().all(|&b| b == b'A'));

    // Deleted record (IN_USE clear), path from parent ref, data still readable.
    let del = db
        .find_path(vol.id, "/deleted.txt")
        .unwrap()
        .expect("deleted.txt");
    assert!(del.deleted);
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &del, 100).unwrap(),
        b"flag{ntfs_deleted}\n"
    );

    // Alternate Data Stream as separate node with negative inode key.
    let ads = db
        .find_path(vol.id, "/streams.txt:hidden")
        .unwrap()
        .expect("ADS node");
    assert!(ads.inode < 0);
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &ads, 100).unwrap(),
        b"flag{ads_secret}"
    );
    let normal = db
        .find_path(vol.id, "/streams.txt")
        .unwrap()
        .expect("streams.txt");
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &normal, 100).unwrap(),
        b"normal"
    );

    // FTS indexes UTF-8 and UTF-16 untouched; deleted files included.
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("ntfs_deleted"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/deleted.txt"));
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("hello ntfs"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/hello.txt"));

    // Triage finds flags in normal, non-resident, deleted, and ADS contents.
    let rep = triage::run(
        &db,
        &TriageOpts {
            quick: true,
            ..Default::default()
        },
    )
    .unwrap();
    let vals: Vec<&str> = rep.flags.iter().map(|f| f.value.as_str()).collect();
    assert!(vals.contains(&"flag{ntfs_native}"), "flags: {vals:?}");
    assert!(vals.contains(&"flag{ntfs_deleted}"), "flags: {vals:?}");
    assert!(vals.contains(&"flag{ads_secret}"), "flags: {vals:?}");
    assert!(rep.deleted.iter().any(|d| d.path == "/deleted.txt"));
}

// ---------------- exFAT synthetic fixture ----------------

fn exfat_ts() -> u32 {
    // 2023-05-01 12:00:00 packed exFAT timestamp.
    (43 << 25) | (5 << 21) | (1 << 16) | (12 << 11)
}

fn exfat_file_entries(
    deleted: bool,
    name: &str,
    first_cluster: u32,
    data_len: u64,
    is_dir: bool,
) -> Vec<[u8; 32]> {
    let nb = utf16le(name);
    let mut e = [0u8; 32];
    e[0] = if deleted { 0x05 } else { 0x85 };
    e[1] = 2; // secondary count
    let attrs: u16 = if is_dir { 0x10 } else { 0x20 };
    e[4..6].copy_from_slice(&attrs.to_le_bytes());
    let ts = exfat_ts().to_le_bytes();
    e[8..12].copy_from_slice(&ts);
    e[12..16].copy_from_slice(&ts);
    e[16..20].copy_from_slice(&ts);
    let mut s = [0u8; 32];
    s[0] = if deleted { 0x40 } else { 0xC0 };
    s[1] = 0; // FAT chain
    s[3] = name.encode_utf16().count() as u8;
    s[20..24].copy_from_slice(&first_cluster.to_le_bytes());
    s[24..32].copy_from_slice(&data_len.to_le_bytes());
    let mut n = [0u8; 32];
    n[0] = if deleted { 0x41 } else { 0xC1 };
    n[2..2 + nb.len()].copy_from_slice(&nb);
    vec![e, s, n]
}

fn make_exfat_image(path: &Path) {
    let bps = 512usize;
    let total_sectors = 2048usize;
    let fat_offset = 24usize;
    let fat_length = 16usize;
    let heap_offset = 40usize;
    let cluster_count = (total_sectors - heap_offset) as u32; // spc = 1
    let mut img = vec![0u8; total_sectors * bps];
    {
        let b = &mut img[0..512];
        b[3..11].copy_from_slice(b"EXFAT   ");
        b[72..80].copy_from_slice(&(total_sectors as u64).to_le_bytes());
        b[80..84].copy_from_slice(&(fat_offset as u32).to_le_bytes());
        b[84..88].copy_from_slice(&(fat_length as u32).to_le_bytes());
        b[88..92].copy_from_slice(&(heap_offset as u32).to_le_bytes());
        b[92..96].copy_from_slice(&cluster_count.to_le_bytes());
        b[96..100].copy_from_slice(&2u32.to_le_bytes()); // root cluster
        b[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        b[108] = 9; // bytes per sector shift
        b[109] = 0; // sectors per cluster shift
        b[110] = 1; // number of FATs
        b[111] = 0x80;
        b[510] = 0x55;
        b[511] = 0xAA;
    }
    // FAT entries: root cluster 2, hello cluster 4, deleted cluster 5 -> EOC.
    let fat = &mut img[fat_offset * bps..(fat_offset + fat_length) * bps];
    for c in [2u32, 4, 5] {
        fat[c as usize * 4..c as usize * 4 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    }
    // Root directory at cluster 2 (heap sector 40).
    let root_off = heap_offset * bps;
    let mut entries: Vec<[u8; 32]> = Vec::new();
    let mut vol = [0u8; 32];
    vol[0] = 0x83;
    vol[1] = 8;
    vol[2..18].copy_from_slice(&utf16le("EXFATVOL"));
    entries.push(vol);
    entries.extend(exfat_file_entries(false, "hello.txt", 4, 12, false));
    entries.extend(exfat_file_entries(true, "gone.txt", 5, 19, false));
    for (i, e) in entries.iter().enumerate() {
        img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
    }
    let cluster_off = |c: u32| heap_offset * bps + (c as usize - 2) * bps;
    let hello = b"hello exfat\n";
    img[cluster_off(4)..cluster_off(4) + hello.len()].copy_from_slice(hello);
    let gone = b"flag{exfat_deleted}";
    img[cluster_off(5)..cluster_off(5) + gone.len()].copy_from_slice(gone);
    fs::write(path, &img).unwrap();
}

#[test]
fn exfat_native_index_read_deleted_fts() {
    let dir = tmpdir("exfat");
    let img_path = dir.join("exfat.img");
    make_exfat_image(&img_path);
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    assert!(summary.logs.iter().any(|l| l.contains("exfat") || l.contains("index")));
    let src_rec = db.source_by_id(summary.source_id).unwrap().unwrap();
    assert!(src_rec.work_path.is_none());
    let vols = db.volumes(summary.source_id).unwrap();
    assert_eq!(vols.len(), 1);
    let vol = &vols[0];
    assert_eq!(vol.fs_type, "exfat");
    assert_eq!(vol.label.as_deref(), Some("EXFATVOL"));

    let hello = db.find_path(vol.id, "/hello.txt").unwrap().expect("hello.txt");
    assert_eq!(ops::read_node_head(&src_rec, vol, &hello, 100).unwrap(), b"hello exfat\n");
    let gone = db.find_path(vol.id, "/gone.txt").unwrap().expect("gone.txt");
    assert!(gone.deleted);
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &gone, 100).unwrap(),
        b"flag{exfat_deleted}"
    );
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("exfat_deleted"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/gone.txt"));
    let rep = triage::run(
        &db,
        &TriageOpts {
            quick: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rep.flags.iter().any(|f| f.value == "flag{exfat_deleted}"));
}

// ---------------- FAT fixture with mtools ----------------

fn have_mtools() -> bool {
    which("mcopy", &["/usr/bin/mcopy", "/bin/mcopy"]).is_some()
        && which("mmd", &["/usr/bin/mmd", "/bin/mmd"]).is_some()
        && which("mdel", &["/usr/bin/mdel", "/bin/mdel"]).is_some()
        && which("mkfs.fat", &["/sbin/mkfs.fat", "/usr/sbin/mkfs.fat", "/sbin/mkfs.vfat"]).is_some()
}

#[test]
fn fat_native_index_lfn_subdir_deleted() {
    if !have_mtools() {
        eprintln!("skip: mtools/mkfs.fat not available");
        return;
    }
    let dir = tmpdir("fat");
    let img = dir.join("fat.img");
    {
        let f = File::create(&img).unwrap();
        f.set_len(8 * 1024 * 1024).unwrap();
    }
    let mkfs = which("mkfs.fat", &["/sbin/mkfs.fat", "/usr/sbin/mkfs.fat", "/sbin/mkfs.vfat"]).unwrap();
    assert!(run(Command::new(&mkfs)
        .args(["-F", "16", "-s", "1", "-n", "FATVOL"])
        .arg(&img)));
    let hello = dir.join("hello.txt");
    fs::write(&hello, b"hello fat\n").unwrap();
    let long = dir.join("long.txt");
    fs::write(&long, b"long name content\n").unwrap();
    let big = dir.join("big.txt");
    fs::write(&big, b"flag{fat_big}\n".iter().copied().cycle().take(5000).collect::<Vec<u8>>()).unwrap();
    let gone = dir.join("gone.txt");
    fs::write(&gone, b"flag{fat_deleted}\n").unwrap();
    let mcopy = which("mcopy", &["/usr/bin/mcopy"]).unwrap();
    let mmd = which("mmd", &["/usr/bin/mmd"]).unwrap();
    let mdel = which("mdel", &["/usr/bin/mdel"]).unwrap();
    assert!(run(Command::new(&mcopy).arg("-i").arg(&img).arg(&hello).arg("::hello.txt")));
    assert!(run(Command::new(&mcopy)
        .arg("-i")
        .arg(&img)
        .arg(&long)
        .arg("::long_file_name.txt")));
    assert!(run(Command::new(&mmd).arg("-i").arg(&img).arg("::sub")));
    assert!(run(Command::new(&mcopy)
        .arg("-i")
        .arg(&img)
        .arg(&big)
        .arg("::sub/big.txt")));
    assert!(run(Command::new(&mcopy).arg("-i").arg(&img).arg(&gone).arg("::gone.txt")));
    assert!(run(Command::new(&mdel).arg("-i").arg(&img).arg("::gone.txt")));

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img, &case).unwrap();
    assert!(summary.logs.iter().any(|l| l.contains("index")), "logs: {:?}", summary.logs);
    let src_rec = db.source_by_id(summary.source_id).unwrap().unwrap();
    assert!(src_rec.work_path.is_none(), "FAT native must not create a raw cache");
    let vol = &db.volumes(summary.source_id).unwrap()[0];
    assert_eq!(vol.fs_type, "fat");
    assert_eq!(vol.label.as_deref(), Some("FATVOL"));

    let h = db.find_path(vol.id, "/hello.txt").unwrap().expect("hello.txt");
    assert_eq!(ops::read_node_head(&src_rec, vol, &h, 100).unwrap(), b"hello fat\n");
    let l = db.find_path(vol.id, "/long_file_name.txt").unwrap().expect("LFN");
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &l, 100).unwrap(),
        b"long name content\n"
    );
    let b = db.find_path(vol.id, "/sub/big.txt").unwrap().expect("sub/big.txt");
    assert_eq!(b.size, 5000);
    let data = ops::read_node_head(&src_rec, vol, &b, 100000).unwrap();
    assert_eq!(data.len(), 5000);
    assert!(data.starts_with(b"flag{fat_big}\n"));
    // Short 8.3 deleted entry: first character is overwritten with 0xE5 by
    // the delete, so the recovered short name loses its first letter.
    let g = db
        .find_path(vol.id, "/_one.txt")
        .unwrap()
        .expect("deleted _one.txt");
    assert!(g.deleted);
    assert!(ops::read_node_head(&src_rec, vol, &g, 100)
        .unwrap()
        .starts_with(b"flag{fat_deleted}"));

    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("fat_big"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/sub/big.txt"));
}

// ---------------- qcow2 fixture with qemu-img + ext4 ----------------

fn make_ext4_src(dir: &Path, src: &Path, size_mb: usize) -> Option<PathBuf> {
    let mkfs = which("mkfs.ext4", &["/sbin/mkfs.ext4", "/usr/sbin/mkfs.ext4"])?;
    let img = dir.join("plain.ext4");
    {
        let f = File::create(&img).unwrap();
        f.set_len((size_mb * 1024 * 1024) as u64).unwrap();
    }
    let ok = run(Command::new(&mkfs)
        .args(["-q", "-F", "-t", "ext4", "-b", "1024", "-L", "QCOWEXT", "-d"])
        .arg(src)
        .arg(&img));
    if ok {
        Some(img)
    } else {
        None
    }
}

#[test]
fn qcow2_native_with_ext4() {
    let Some(qemu) = which("qemu-img", &["/usr/bin/qemu-img", "/usr/local/bin/qemu-img"]) else {
        eprintln!("skip: qemu-img not available");
        return;
    };
    if which("mkfs.ext4", &["/sbin/mkfs.ext4", "/usr/sbin/mkfs.ext4"]).is_none() {
        eprintln!("skip: mkfs.ext4 not available");
        return;
    }
    let dir = tmpdir("qcow2");
    let src = dir.join("src");
    fs::create_dir_all(src.join("etc")).unwrap();
    fs::write(src.join("etc/flag.txt"), b"flag{qcow2_native}\n").unwrap();
    let Some(ext) = make_ext4_src(&dir, &src, 16) else {
        eprintln!("skip: mkfs.ext4 gagal membuat fixture");
        return;
    };
    let qcow = dir.join("disk.qcow2");
    assert!(run(Command::new(&qemu)
        .args(["convert", "-f", "raw", "-O", "qcow2"])
        .arg(&ext)
        .arg(&qcow)));
    let img = Image::open(&qcow).unwrap();
    assert!(img.native_readable());
    assert_eq!(img.backend_name(), "qcow2-native");
    assert!(img.size >= 16 * 1024 * 1024);

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &qcow, &case).unwrap();
    let src_rec = db.source_by_id(summary.source_id).unwrap().unwrap();
    assert!(src_rec.work_path.is_none(), "qcow2 native must not create a raw cache");
    let vol = &db.volumes(summary.source_id).unwrap()[0];
    assert_eq!(vol.fs_type, "ext");
    assert_eq!(vol.label.as_deref(), Some("QCOWEXT"));
    let flag = db.find_path(vol.id, "/etc/flag.txt").unwrap().expect("flag.txt");
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &flag, 100).unwrap(),
        b"flag{qcow2_native}\n"
    );
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("qcow2_native"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/etc/flag.txt"));
}

// ---------------- Carver ----------------

#[test]
fn carve_jpg_png_pdf_zip_from_raw_image() {
    let dir = tmpdir("carve");
    let img_path = dir.join("dump.bin");
    let jpeg = b"\xFF\xD8\xFF\xE0JPEGDATA\xFF\xD9";
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x00IHDRDATA\x00\x00\x00\x00IEND\xAE\x42\x60\x82";
    let pdf = b"%PDF-1.4\nhello carve\n%%EOF";
    let zip = b"PK\x03\x04LOCALDATA\x00\x00PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
    let mut dump = vec![0xABu8; 4096];
    let mut offs = Vec::new();
    for blob in [jpeg.as_slice(), png.as_slice(), pdf.as_slice(), zip.as_slice()] {
        dump.extend_from_slice(&vec![0x11u8; 777]);
        offs.push(dump.len());
        dump.extend_from_slice(blob);
    }
    dump.extend_from_slice(&[0xCDu8; 1024]);
    fs::write(&img_path, &dump).unwrap();

    let img = Image::open(&img_path).unwrap();
    let view = View::plain(&img, 0, img.size);
    let out = dir.join("out");
    let rep = carve(&view, &out, &CarveOpts::default()).unwrap();
    assert_eq!(rep.files.len(), 4, "files: {:?}", rep.files);
    let kinds: Vec<&str> = rep.files.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, vec!["jpg", "png", "pdf", "zip"]);
    let expected = [jpeg.as_slice(), png.as_slice(), pdf.as_slice(), zip.as_slice()];
    for (i, f) in rep.files.iter().enumerate() {
        assert_eq!(f.offset, offs[i] as u64);
        assert_eq!(f.size, expected[i].len() as u64);
        assert_eq!(fs::read(&f.path).unwrap(), expected[i]);
    }
    assert_eq!(rep.total_bytes, expected.iter().map(|b| b.len() as u64).sum::<u64>());
    assert!(!rep.truncated);

    // Limit: only one file then truncated flag.
    let out2 = dir.join("out2");
    let rep2 = carve(
        &view,
        &out2,
        &CarveOpts {
            max_files: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(rep2.files.len(), 1);
    assert!(rep2.truncated);
}
