//! Integration tests for M10: Timeline Cluster aggregation, deleted-file
//! artifact query (indexed `node.deleted=1`, no recovery/carving), and the
//! native carving helper (`carve::scan`) is covered in `m11.rs`.
//! Synthetic exFAT fixtures only; no external tools.

use std::fs;
use std::path::{Path, PathBuf};

use forcore::cluster;
use forcore::db::Db;
use forcore::ops;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m10_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn exfat_ts() -> u32 {
    (43 << 25) | (5 << 21) | (1 << 16) | (12 << 11)
}

fn utf16z(s: &str, max_units: usize) -> Vec<u8> {
    let mut v = vec![0u8; max_units * 2];
    for (i, u) in s.encode_utf16().take(max_units).enumerate() {
        v[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    v
}

/// Build a synthetic exFAT image (1024-byte contiguous clusters) with the
/// given root-level files.
fn make_exfat_files(path: &Path, files: &[(&str, &[u8])]) {
    let bps = 512usize;
    let spc = 2usize;
    let cluster_size = bps * spc;
    let total_sectors = 8192usize;
    let fat_offset = 24usize;
    let fat_length = 32usize;
    let heap_offset = fat_offset + fat_length;
    let cluster_count = ((total_sectors - heap_offset) * bps / cluster_size) as u32;
    let mut img = vec![0u8; total_sectors * bps];
    {
        let b = &mut img[0..512];
        b[3..11].copy_from_slice(b"EXFAT   ");
        b[72..80].copy_from_slice(&(total_sectors as u64).to_le_bytes());
        b[80..84].copy_from_slice(&(fat_offset as u32).to_le_bytes());
        b[84..88].copy_from_slice(&(fat_length as u32).to_le_bytes());
        b[88..92].copy_from_slice(&(heap_offset as u32).to_le_bytes());
        b[92..96].copy_from_slice(&cluster_count.to_le_bytes());
        b[96..100].copy_from_slice(&2u32.to_le_bytes());
        b[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        b[108] = 9;
        b[109] = 1;
        b[110] = 1;
        b[111] = 0x80;
        b[510] = 0x55;
        b[511] = 0xAA;
    }
    let cluster_off = |c: u32| heap_offset * bps + (c as usize - 2) * cluster_size;
    img[fat_offset * bps + 2 * 4..fat_offset * bps + 2 * 4 + 4]
        .copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

    let mut entries: Vec<[u8; 32]> = Vec::new();
    let mut label = [0u8; 32];
    label[0] = 0x83;
    label[1] = 6;
    label[2..2 + 12].copy_from_slice(&utf16z("M10VOL", 6));
    entries.push(label);

    let mut next_cluster = 3u32;
    for (name, data) in files {
        let len = data.len();
        let start = next_cluster;
        let clusters = ((len.max(1) + cluster_size - 1) / cluster_size) as u32;
        let off = cluster_off(start);
        img[off..off + len].copy_from_slice(data);
        next_cluster += clusters;

        let mut e = [0u8; 32];
        e[0] = 0x85;
        e[1] = 2;
        let attrs: u16 = 0x20;
        e[4..6].copy_from_slice(&attrs.to_le_bytes());
        let ts = exfat_ts().to_le_bytes();
        e[8..12].copy_from_slice(&ts);
        e[12..16].copy_from_slice(&ts);
        e[16..20].copy_from_slice(&ts);

        let mut s = [0u8; 32];
        s[0] = 0xC0;
        s[1] = 0x02;
        s[3] = name.encode_utf16().count() as u8;
        s[20..24].copy_from_slice(&start.to_le_bytes());
        s[24..32].copy_from_slice(&(len as u64).to_le_bytes());

        let mut n = [0u8; 32];
        n[0] = 0xC1;
        let nb = utf16z(name, 15);
        n[2..2 + nb.len()].copy_from_slice(&nb);
        entries.push(e);
        entries.push(s);
        entries.push(n);
    }
    assert!(entries.len() <= cluster_size / 32, "root dir too large");
    let root_off = cluster_off(2);
    for (i, e) in entries.iter().enumerate() {
        img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
    }
    fs::write(path, &img).unwrap();
}

fn set_mtime(db: &Db, vol_id: i64, name: &str, ts: i64) {
    let node = db.find_path(vol_id, &format!("/{name}")).unwrap().unwrap();
    db.conn
        .execute(
            "UPDATE node SET mtime=?1 WHERE id=?2",
            rusqlite::params![ts, node.id],
        )
        .unwrap();
}

#[test]
fn m10_cluster_buckets_align_and_filter_by_source_and_range() {
    let dir = tmpdir("cluster");
    let img1 = dir.join("one.img");
    let img2 = dir.join("two.img");
    make_exfat_files(
        &img1,
        &[("a.txt", b"a"), ("b.txt", b"b"), ("c.txt", b"c")],
    );
    make_exfat_files(&img2, &[("d.txt", b"d"), ("e.log", b"e")]);
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let s1 = ops::add_source(&mut db, &img1, &case).unwrap();
    let s2 = ops::add_source(&mut db, &img2, &case).unwrap();
    let v1 = db.volumes(s1.source_id).unwrap().remove(0);
    let v2 = db.volumes(s2.source_id).unwrap().remove(0);

    let lo = 1_700_000_000i64;
    let t_a = lo;
    let t_b = lo + 3 * 3600;
    let t_c = lo + 3 * 3600 + 1800;
    let t_d = lo + 10 * 3600;
    let t_e = lo + 30 * 3600;
    set_mtime(&db, v1.id, "a.txt", t_a);
    set_mtime(&db, v1.id, "b.txt", t_b);
    set_mtime(&db, v1.id, "c.txt", t_c);
    set_mtime(&db, v2.id, "d.txt", t_d);
    set_mtime(&db, v2.id, "e.log", t_e);

    let all = cluster::build(&db, None, None, None, None).unwrap();
    assert_eq!(all.dated_files, 5);
    assert_eq!(all.min, Some(t_a));
    assert_eq!(all.max, Some(t_e));
    assert_eq!(all.buckets.iter().map(|b| b.total).sum::<i64>(), 5);
    // Empty hours are skipped: active hours at 0, 3, 10, 30.
    assert_eq!(all.buckets.len(), 4, "buckets: {:?}", all.buckets);
    let gap_bucket = all
        .buckets
        .iter()
        .find(|b| b.start == lo + 3 * 3600)
        .unwrap();
    assert_eq!(gap_bucket.allocated, 2);
    assert_eq!(gap_bucket.end, lo + 4 * 3600);

    // Mark one deleted; cluster reports allocated + deleted counts.
    let b = db.find_path(v1.id, "/b.txt").unwrap().unwrap();
    db.conn
        .execute("UPDATE node SET deleted=1 WHERE id=?1", [b.id])
        .unwrap();
    let with_del = cluster::build(&db, None, None, None, Some(3600)).unwrap();
    let h3 = with_del
        .buckets
        .iter()
        .find(|x| x.start == lo + 3 * 3600)
        .unwrap();
    assert_eq!(h3.allocated, 1);
    assert_eq!(h3.deleted, 1);
    assert_eq!(h3.total, 2);

    // Source filter scopes min/max/buckets.
    let only1 = cluster::build(&db, Some(s1.source_id), None, None, None).unwrap();
    assert_eq!(only1.source_id, Some(s1.source_id));
    assert_eq!(only1.dated_files, 3);
    assert_eq!(only1.min, Some(t_a));
    assert_eq!(only1.max, Some(t_c));
    let only2 = cluster::build(&db, Some(s2.source_id), None, None, None).unwrap();
    assert_eq!(only2.dated_files, 2);
    assert_eq!(only2.min, Some(t_d));
    assert_eq!(only2.max, Some(t_e));

    // Range filter restricts events.
    let ranged = cluster::build(&db, None, Some(lo + 5 * 3600), Some(lo + 12 * 3600), None).unwrap();
    assert_eq!(ranged.dated_files, 1);
    assert_eq!(ranged.min, Some(t_d));
    assert_eq!(ranged.max, Some(t_d));

    // Empty range yields no buckets.
    let empty = cluster::build(&db, None, Some(lo + 100 * 3600), Some(lo + 200 * 3600), None).unwrap();
    assert_eq!(empty.dated_files, 0);
    assert!(empty.buckets.is_empty());

    // Unknown source is an error.
    assert!(cluster::build(&db, Some(99999), None, None, None).is_err());

    // More than 72 active buckets are merged into at most 72.
    for i in 0..80i64 {
        db.conn
            .execute(
                "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode, uid, gid, mtime, deleted)
                 VALUES(?1, ?2, '/', ?3, ?4, 1, 1, 0, 0, 0, ?5, 0)",
                rusqlite::params![
                    v2.id,
                    1000 + i,
                    format!("/extra_{i}.txt"),
                    format!("extra_{i}.txt"),
                    lo + 1000 * 3600 + i * 3600
                ],
            )
            .unwrap();
    }
    let many = cluster::build(&db, Some(s2.source_id), None, None, Some(3600)).unwrap();
    assert!(many.buckets.len() <= 72, "buckets={}", many.buckets.len());
    assert_eq!(
        many.buckets.iter().map(|b| b.total).sum::<i64>(),
        many.dated_files
    );
    assert!(!many.notes.is_empty());
}

#[test]
fn m10_deleted_files_query_filters_and_limits() {
    let dir = tmpdir("deleted");
    let img1 = dir.join("one.img");
    let img2 = dir.join("two.img");
    make_exfat_files(
        &img1,
        &[("keep.txt", b"k"), ("secret.txt", b"top secret"), ("photo.jpg", b"x")],
    );
    make_exfat_files(&img2, &[("gone.txt", b"gone"), ("other.log", b"o")]);
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let s1 = ops::add_source(&mut db, &img1, &case).unwrap();
    let s2 = ops::add_source(&mut db, &img2, &case).unwrap();
    let v1 = db.volumes(s1.source_id).unwrap().remove(0);
    let v2 = db.volumes(s2.source_id).unwrap().remove(0);

    let mark = |db: &Db, vol: i64, name: &str, ts: i64| {
        let n = db.find_path(vol, &format!("/{name}")).unwrap().unwrap();
        db.conn
            .execute(
                "UPDATE node SET deleted=1, mtime=?1 WHERE id=?2",
                rusqlite::params![ts, n.id],
            )
            .unwrap();
    };
    mark(&db, v1.id, "secret.txt", 1_700_000_200);
    mark(&db, v1.id, "photo.jpg", 1_700_000_100);
    mark(&db, v2.id, "gone.txt", 1_700_000_300);

    let (total, rows) = db.deleted_files(None, None, 100).unwrap();
    assert_eq!(total, 3);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.node.deleted));
    assert!(rows.iter().any(|r| r.node.name == "secret.txt" && r.fs_type == "exfat"));
    // Ordered by mtime desc.
    assert_eq!(rows[0].node.name, "gone.txt");
    assert_eq!(rows[1].node.name, "secret.txt");
    assert_eq!(rows[1].source_id, s1.source_id);

    // Text filter matches path/name, case-insensitive.
    let (t_txt, r_txt) = db.deleted_files(None, Some("SECRET"), 100).unwrap();
    assert_eq!(t_txt, 1);
    assert_eq!(r_txt[0].node.path, "/secret.txt");
    let (t_jpg, r_jpg) = db.deleted_files(None, Some(".jpg"), 100).unwrap();
    assert_eq!(t_jpg, 1);
    assert_eq!(r_jpg[0].node.name, "photo.jpg");
    let (t_none, r_none) = db.deleted_files(None, Some("keep"), 100).unwrap();
    assert_eq!(t_none, 0);
    assert!(r_none.is_empty());

    // Source filter.
    let (t_s1, r_s1) = db.deleted_files(Some(s1.source_id), None, 100).unwrap();
    assert_eq!(t_s1, 2);
    assert_eq!(r_s1.len(), 2);
    let (t_s2, r_s2) = db.deleted_files(Some(s2.source_id), None, 100).unwrap();
    assert_eq!(t_s2, 1);
    assert_eq!(r_s2[0].node.name, "gone.txt");

    // Limit keeps total but pages rows.
    let (t_lim, r_lim) = db.deleted_files(None, None, 2).unwrap();
    assert_eq!(t_lim, 3);
    assert_eq!(r_lim.len(), 2);

    // Allocated files are never listed.
    let (_, r_all) = db.deleted_files(None, None, 100).unwrap();
    assert!(r_all.iter().all(|r| r.node.name != "keep.txt"));
    assert!(r_all.iter().all(|r| r.node.name != "other.log"));
}
