//! Integration tests for M11: native Rust signature carving (JPEG/PNG/PDF/ZIP)
//! on a logical volume `View` — scan offsets/sizes, extract on demand, export
//! to a host temp folder with overwrite guard, and verify the evidence image
//! is never modified. No PhotoRec or external binaries.

use std::fs;
use std::path::{Path, PathBuf};

use forcore::carve::{self, CarveOpts};
use forcore::db::Db;
use forcore::image::Image;
use forcore::ops;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m11_{}_{}", tag, std::process::id()));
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
    label[2..2 + 12].copy_from_slice(&utf16z("M11VOL", 6));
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
        e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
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
    let root_off = cluster_off(2);
    for (i, e) in entries.iter().enumerate() {
        img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
    }
    fs::write(path, &img).unwrap();
}

fn jpeg_bytes() -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    v.extend_from_slice(b"JFIF\0");
    v.extend_from_slice(&[0x11; 100]);
    v.extend_from_slice(&[0xFF, 0xD9]);
    v
}

fn png_bytes() -> Vec<u8> {
    let mut v = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    // IHDR chunk (length + type + payload + crc) with arbitrary bytes.
    v.extend_from_slice(&13u32.to_be_bytes());
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&[0x22; 13]);
    v.extend_from_slice(&[0x33; 4]);
    // IEND chunk: length 0, type IEND, crc.
    v.extend_from_slice(&0u32.to_be_bytes());
    v.extend_from_slice(b"IEND");
    v.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
    v
}

fn pdf_bytes() -> Vec<u8> {
    let mut v = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n".to_vec();
    v.extend_from_slice(&[0x44; 64]);
    v.extend_from_slice(b"\n%%EOF");
    v
}

fn zip_bytes() -> Vec<u8> {
    let mut v = b"PK\x03\x04".to_vec();
    v.extend_from_slice(&[0x55; 32]);
    // End of central directory: PK\x05\x06 + 18 bytes, comment length 0.
    v.extend_from_slice(b"PK\x05\x06");
    v.extend_from_slice(&[0u8; 18]);
    v
}

#[test]
fn m11_carve_scan_extract_export_and_evidence_readonly() {
    let dir = tmpdir("scan");
    let img_path = dir.join("disk.img");
    let jpg = jpeg_bytes();
    let png = png_bytes();
    let pdf = pdf_bytes();
    let zip = zip_bytes();
    make_exfat_files(
        &img_path,
        &[
            ("photo.jpg", &jpg),
            ("image.png", &png),
            ("doc.pdf", &pdf),
            ("archive.zip", &zip),
            ("notes.txt", b"no signature here"),
        ],
    );
    let evidence_before = fs::read(&img_path).unwrap();

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    let vol = db.volumes(summary.source_id).unwrap().remove(0);
    assert_eq!(vol.fs_type, "exfat");

    let img = Image::open(&img_path).unwrap();
    let view = ops::open_view_with_key(&img, &vol, None).unwrap();

    let opts = CarveOpts::default();
    let idx = carve::scan(&view, &opts).unwrap();
    assert!(!idx.truncated);
    let kinds: Vec<&str> = idx.files.iter().map(|h| h.kind.as_str()).collect();
    for expected in ["jpg", "png", "pdf", "zip"] {
        assert!(
            kinds.contains(&expected),
            "missing {expected} in {:?}",
            idx.files
        );
    }
    assert!(idx.files.iter().all(|h| h.size >= 4));
    assert_eq!(idx.files.len(), 4, "files: {:?}", idx.files);

    // Extract each hit by offset/kind and compare with the original bytes.
    let expected = [("jpg", &jpg), ("png", &png), ("pdf", &pdf), ("zip", &zip)];
    for (kind, data) in expected {
        let hit = idx.files.iter().find(|h| h.kind == kind).unwrap();
        assert_eq!(hit.ext, kind);
        let got = carve::extract_at(&view, hit.offset, kind, 1024 * 1024).unwrap();
        assert_eq!(&got, data, "extracted {kind} mismatch");
    }

    // Export to a host temp folder, overwrite guard, cleanup.
    let out_dir = dir.join("out");
    fs::create_dir_all(&out_dir).unwrap();
    let hit = idx.files.iter().find(|h| h.kind == "jpg").unwrap();
    let exported = carve::export_at(&view, hit.offset, "jpg", &out_dir, false).unwrap();
    assert!(exported.is_file());
    assert_eq!(fs::read(&exported).unwrap(), jpg);
    assert_eq!(exported.extension().and_then(|s| s.to_str()), Some("jpg"));
    let err = carve::export_at(&view, hit.offset, "jpg", &out_dir, false).unwrap_err();
    assert!(
        format!("{err:#}").contains("already exists"),
        "err: {err:#}"
    );
    let exported2 = carve::export_at(&view, hit.offset, "jpg", &out_dir, true).unwrap();
    assert_eq!(exported2, exported);
    let png_out = carve::export_at(&view, idx.files.iter().find(|h| h.kind == "png").unwrap().offset, "png", &out_dir, false).unwrap();
    assert_eq!(fs::read(&png_out).unwrap(), png);
    fs::remove_dir_all(&out_dir).unwrap();
    assert!(!out_dir.exists());

    // Errors for bad kind/offset.
    assert!(carve::extract_at(&view, hit.offset, "exe", 1024).is_err());
    assert!(carve::extract_at(&view, view.size + 10, "jpg", 1024).is_err());

    // max_files truncation.
    let one = CarveOpts {
        max_files: 1,
        ..CarveOpts::default()
    };
    let idx1 = carve::scan(&view, &one).unwrap();
    assert_eq!(idx1.files.len(), 1);
    assert!(idx1.truncated);

    // Evidence image is untouched by scan/extract/export.
    let evidence_after = fs::read(&img_path).unwrap();
    assert_eq!(evidence_before, evidence_after);
    assert_eq!(evidence_before.len(), fs::metadata(&img_path).unwrap().len() as usize);
}
