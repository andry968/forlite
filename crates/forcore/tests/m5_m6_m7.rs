//! Integration tests for M5 (case store + export), M6 (inspector: type/MIME,
//! metadata, hashes, hash cache), and M7 (strings, archive listing/extraction,
//! OOXML documents). Synthetic fixtures only; no external tools required.

use std::fs;
use std::path::{Path, PathBuf};

use forcore::archive;
use forcore::cases;
use forcore::db::Db;
use forcore::document::{parse_document, DocumentView};
use forcore::image::Image;
use forcore::inspect;
use forcore::ops;
use forcore::view::View;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m567_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

// ---------------- helpers ----------------

fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let off = out.len() as u32;
        let nb = name.as_bytes();
        // Local header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0x0021u16.to_le_bytes()); // 1980-01-01
        out.extend_from_slice(&0u32.to_le_bytes()); // crc
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
        // Central directory entry
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x0021u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_off = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn make_tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in files {
        let mut h = [0u8; 512];
        let nb = name.as_bytes();
        h[..nb.len()].copy_from_slice(nb);
        h[100..108].copy_from_slice(b"0000644\0");
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", data.len());
        h[124..136].copy_from_slice(size.as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].copy_from_slice(b"        ");
        h[156] = b'0';
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        out.extend_from_slice(&vec![0u8; pad]);
    }
    out.extend_from_slice(&vec![0u8; 1024]);
    out
}

fn png_chunk(ty: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(data.len() as u32).to_be_bytes());
    v.extend_from_slice(ty);
    v.extend_from_slice(data);
    v.extend_from_slice(&[0u8; 4]); // CRC (parser does not verify)
    v
}

fn make_png() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = vec![0u8; 13];
    ihdr[0..4].copy_from_slice(&640u32.to_be_bytes());
    ihdr[4..8].copy_from_slice(&480u32.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 2;
    v.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    v.extend_from_slice(&png_chunk(b"tEXt", b"Author\0Buffy"));
    v.extend_from_slice(&png_chunk(b"IEND", &[]));
    v
}

fn make_jpeg() -> Vec<u8> {
    // Little-endian TIFF with IFD0 {Make inline, ExifIFD pointer} and Exif
    // IFD containing DateTimeOriginal.
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&8u32.to_le_bytes());
    // IFD0 at 8
    tiff.extend_from_slice(&2u16.to_le_bytes());
    // Make (0x010f), ASCII, count 4 -> inline "Cam\0"
    tiff.extend_from_slice(&0x010fu16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&4u32.to_le_bytes());
    tiff.extend_from_slice(b"Cam\0");
    // ExifIFD pointer (0x8769), LONG, count 1, offset 38
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&38u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    assert_eq!(tiff.len(), 38);
    // Exif IFD at 38
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x9003u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&20u32.to_le_bytes());
    tiff.extend_from_slice(&56u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    assert_eq!(tiff.len(), 56);
    tiff.extend_from_slice(b"2020:01:02 03:04:05\0");
    let mut jpg = Vec::new();
    jpg.extend_from_slice(&[0xFF, 0xD8]);
    jpg.extend_from_slice(&[0xFF, 0xE1]);
    let len = (2 + 6 + tiff.len()) as u16;
    jpg.extend_from_slice(&len.to_be_bytes());
    jpg.extend_from_slice(b"Exif\0\0");
    jpg.extend_from_slice(&tiff);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    jpg
}

// ---------------- synthetic exFAT with a subfolder ----------------

fn exfat_ts() -> u32 {
    (43 << 25) | (5 << 21) | (1 << 16) | (12 << 11)
}

fn exfat_file_entries(name: &str, first_cluster: u32, data_len: u64, is_dir: bool) -> Vec<[u8; 32]> {
    let nb: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut e = [0u8; 32];
    e[0] = 0x85;
    e[1] = 2;
    let attrs: u16 = if is_dir { 0x10 } else { 0x20 };
    e[4..6].copy_from_slice(&attrs.to_le_bytes());
    let ts = exfat_ts().to_le_bytes();
    e[8..12].copy_from_slice(&ts);
    e[12..16].copy_from_slice(&ts);
    e[16..20].copy_from_slice(&ts);
    let mut s = [0u8; 32];
    s[0] = 0xC0;
    s[1] = 0; // FAT chain
    s[3] = name.encode_utf16().count() as u8;
    s[20..24].copy_from_slice(&first_cluster.to_le_bytes());
    s[24..32].copy_from_slice(&data_len.to_le_bytes());
    let mut n = [0u8; 32];
    n[0] = 0xC1;
    n[2..2 + nb.len()].copy_from_slice(&nb);
    vec![e, s, n]
}

fn make_exfat_image(path: &Path) {
    let bps = 512usize;
    let total_sectors = 2048usize;
    let fat_offset = 24usize;
    let fat_length = 16usize;
    let heap_offset = 40usize;
    let cluster_count = (total_sectors - heap_offset) as u32;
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
        b[109] = 0;
        b[110] = 1;
        b[111] = 0x80;
        b[510] = 0x55;
        b[511] = 0xAA;
    }
    let fat = &mut img[fat_offset * bps..(fat_offset + fat_length) * bps];
    for c in [2u32, 3, 4, 5] {
        fat[c as usize * 4..c as usize * 4 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    }
    let cluster_off = |c: u32| heap_offset * bps + (c as usize - 2) * bps;
    // Root dir at cluster 2
    let mut root: Vec<[u8; 32]> = Vec::new();
    let mut vol = [0u8; 32];
    vol[0] = 0x83;
    vol[1] = 8;
    let vn: Vec<u8> = "EXFATVOL".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    vol[2..2 + vn.len()].copy_from_slice(&vn);
    root.push(vol);
    root.extend(exfat_file_entries("hello.txt", 4, 17, false));
    root.extend(exfat_file_entries("sub", 3, 0, true));
    let root_off = cluster_off(2);
    for (i, e) in root.iter().enumerate() {
        img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
    }
    // Sub dir at cluster 3
    let sub_entries = exfat_file_entries("nested.txt", 5, 13, false);
    let sub_off = cluster_off(3);
    for (i, e) in sub_entries.iter().enumerate() {
        img[sub_off + i * 32..sub_off + (i + 1) * 32].copy_from_slice(e);
    }
    let hello = b"hello exfat text\n";
    img[cluster_off(4)..cluster_off(4) + hello.len()].copy_from_slice(hello);
    let nested = b"nested exfat\n";
    img[cluster_off(5)..cluster_off(5) + nested.len()].copy_from_slice(nested);
    fs::write(path, &img).unwrap();
}

// ---------------- M5: case store + export ----------------

#[test]
fn m5_case_registry_create_list_delete() {
    let dir = tmpdir("cases");
    let cases_dir = dir.join("cases");
    let a = cases::create_case(&cases_dir, "Case Alpha").unwrap();
    let b = cases::create_case(&cases_dir, "Case Beta").unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.title, "Case Alpha");
    assert_eq!(a.source_count, 0);
    assert!(a.path.is_file());
    assert!(cases::valid_id(&a.id));
    assert!(!cases::valid_id("../evil"));
    assert!(!cases::valid_id("a/b"));
    assert!(cases::case_path(&cases_dir, "../x").is_err());

    // Opening the DB lets us change the title; listing reflects it.
    {
        let db = Db::open(&a.path).unwrap();
        db.set_meta("title", "Renamed Case").unwrap();
    }
    let list = cases::list_cases(&cases_dir).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|c| c.id == a.id && c.title == "Renamed Case"));
    assert_eq!(cases::title_for_path(&b.path), "Case Beta");

    cases::delete_case(&cases_dir, &b.id).unwrap();
    assert!(!b.path.exists());
    let list = cases::list_cases(&cases_dir).unwrap();
    assert_eq!(list.len(), 1);
    assert!(cases::delete_case(&cases_dir, &b.id).is_err());
}

#[test]
fn m5_export_file_folder_overwrite_and_traversal() {
    let dir = tmpdir("export");
    let img_path = dir.join("exfat.img");
    make_exfat_image(&img_path);
    let case_path = dir.join("case.db");
    let mut db = Db::open(&case_path).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case_path).unwrap();
    let src = db.source_by_id(summary.source_id).unwrap().unwrap();
    let vol = &db.volumes(summary.source_id).unwrap()[0];
    assert_eq!(vol.fs_type, "exfat");

    // Single file export.
    let hello = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut progress_calls = 0usize;
    let mut prog = |_done: u64, _total: u64, _cur: &str| progress_calls += 1;
    let s = ops::export_node(&db, &src, vol, &hello, &dest, false, None, &mut prog).unwrap();
    assert_eq!(s.files, 1);
    assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), b"hello exfat text\n");
    assert!(progress_calls >= 2);

    // Second export without overwrite fails clearly; overwrite succeeds.
    let err = ops::export_node(&db, &src, vol, &hello, &dest, false, None, &mut noop())
        .unwrap_err()
        .to_string();
    assert!(err.contains("already exists"), "err: {err}");
    fs::write(dest.join("hello.txt"), b"old").unwrap();
    ops::export_node(&db, &src, vol, &hello, &dest, true, None, &mut noop()).unwrap();
    assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), b"hello exfat text\n");

    // Folder export preserves relative paths and skips nothing readable.
    let sub = db.find_path(vol.id, "/sub").unwrap().unwrap();
    let s = ops::export_node(&db, &src, vol, &sub, &dest, false, None, &mut noop()).unwrap();
    assert_eq!(s.files, 1);
    assert_eq!(fs::read(dest.join("sub/nested.txt")).unwrap(), b"nested exfat\n");
    assert!(sub.kind == forcore::db::KIND_DIR);

    // Path traversal attempt via a crafted node name is rejected.
    let mut evil = hello.clone();
    evil.name = "../escape.txt".into();
    let err = ops::export_node(&db, &src, vol, &evil, &dest, true, None, &mut noop())
        .unwrap_err()
        .to_string();
    assert!(err.contains("unsafe path component"), "err: {err}");
    assert!(!dir.join("escape.txt").exists());
}

fn noop() -> impl FnMut(u64, u64, &str) {
    |_, _, _| {}
}

// ---------------- M6: type/MIME, metadata, hash ----------------

#[test]
fn m6_type_detection_and_mime() {
    let png = make_png();
    let t = inspect::detect_type("pic.png", &png);
    assert_eq!(t.mime, "image/png");
    assert_eq!(t.viewer.as_deref(), Some("image"));

    let jpg = make_jpeg();
    assert_eq!(inspect::detect_type("pic.bin", &jpg).mime, "image/jpeg");

    let pdf = b"%PDF-1.4 hello";
    let t = inspect::detect_type("doc.pdf", pdf);
    assert_eq!(t.mime, "application/pdf");
    assert_eq!(t.viewer.as_deref(), Some("document"));

    let zip = make_zip(&[("hello.txt", b"hi")]);
    let t = inspect::detect_type("bundle.zip", &zip);
    assert_eq!(t.mime, "application/zip");
    assert_eq!(t.viewer.as_deref(), Some("archive"));

    let docx = make_zip(&[("word/document.xml", b"<w:document/>")]);
    let t = inspect::detect_type("report.docx", &docx);
    assert!(t.mime.contains("wordprocessingml"), "mime: {}", t.mime);
    assert_eq!(t.viewer.as_deref(), Some("document"));

    let t = inspect::detect_type("note.txt", b"hello world\n");
    assert_eq!(t.mime, "text/plain");
    assert!(t.viewer.is_none());

    let t = inspect::detect_type("image.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>");
    assert_eq!(t.mime, "image/svg+xml");
    assert_eq!(t.viewer.as_deref(), Some("image"));

    let t = inspect::detect_type("data.json", b"{\"a\":1}");
    assert_eq!(t.mime, "application/json");
    let t = inspect::detect_type("bin", b"\x7fELF\x02\x01\x01");
    assert_eq!(t.category, "binary");
}

#[test]
fn m6_metadata_parsers_png_jpeg_pdf_ooxml() {
    let png = make_png();
    let rep = inspect::parse_metadata("pic.png", &png);
    let get = |k: &str| rep.entries.iter().find(|e| e.key == k).map(|e| e.value.clone());
    assert_eq!(get("Image.Width").as_deref(), Some("640"));
    assert_eq!(get("Image.Height").as_deref(), Some("480"));
    assert_eq!(get("PNG.Text.Author").as_deref(), Some("Buffy"));

    let jpg = make_jpeg();
    let rep = inspect::parse_metadata("pic.jpg", &jpg);
    let get = |k: &str| rep.entries.iter().find(|e| e.key == k).map(|e| e.value.clone());
    assert_eq!(get("Exif.Make").as_deref(), Some("Cam"));
    assert_eq!(get("Exif.DateTimeOriginal").as_deref(), Some("2020:01:02 03:04:05"));

    let pdf = b"%PDF-1.4\n1 0 obj\n<< /Title (Hello PDF) /Author (Alice) /Creator (ForliteTest) /Producer (Unit) /CreationDate (D:20200102030405Z) >>\nendobj\n2 0 obj\n<< /Type /Pages /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n%%EOF";
    let rep = inspect::parse_metadata("doc.pdf", pdf);
    let get = |k: &str| rep.entries.iter().find(|e| e.key == k).map(|e| e.value.clone());
    assert_eq!(get("PDF.Title").as_deref(), Some("Hello PDF"));
    assert_eq!(get("PDF.Author").as_deref(), Some("Alice"));
    assert_eq!(get("PDF.Creator").as_deref(), Some("ForliteTest"));
    assert_eq!(get("PDF.Pages").as_deref(), Some("1"));

    let core = b"<?xml version=\"1.0\"?><cp:coreProperties><dc:title>My Doc</dc:title><dc:creator>Alice</dc:creator><cp:keywords>a,b</cp:keywords></cp:coreProperties>";
    let docx = make_zip(&[
        ("word/document.xml", b"<w:document/>"),
        ("docProps/core.xml", core.as_slice()),
    ]);
    let rep = inspect::parse_metadata("report.docx", &docx);
    let get = |k: &str| rep.entries.iter().find(|e| e.key == k).map(|e| e.value.clone());
    assert_eq!(get("OOXML.Title").as_deref(), Some("My Doc"));
    assert_eq!(get("OOXML.Creator").as_deref(), Some("Alice"));
    assert_eq!(get("OOXML.Keywords").as_deref(), Some("a,b"));
}

#[test]
fn m6_md5_and_sha256_streaming_and_hash_cache() {
    // RFC 1321 test vectors.
    let md5_hex = |data: &[u8]| {
        let mut m = inspect::Md5::new();
        m.update(data);
        m.finish_hex()
    };
    assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        md5_hex(b"The quick brown fox jumps over the lazy dog"),
        "9e107d9d372bb6826bd81d3542a419d6"
    );

    let dir = tmpdir("hash");
    let raw = dir.join("raw.bin");
    fs::write(&raw, b"hello world").unwrap();
    let img = Image::open(&raw).unwrap();
    let view = View::plain(&img, 0, img.size);
    let (sha, sha1, md5) = inspect::hash_view(&view, img.size).unwrap();
    assert_eq!(
        sha,
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
    );
    assert_eq!(sha1, "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed");
    assert_eq!(md5, "5eb63bbbe01eeed093cb22bb8f5acdc3");

    // hash_cache: store, read, and cascade delete when nodes are cleared.
    let img_path = dir.join("exfat.img");
    make_exfat_image(&img_path);
    let case_path = dir.join("case.db");
    let mut db = Db::open(&case_path).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case_path).unwrap();
    let vol = &db.volumes(summary.source_id).unwrap()[0];
    let hello = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
    assert!(db.get_hash_cache(hello.id).unwrap().is_none());
    db.put_hash_cache(hello.id, hello.size, &sha, &sha1, &md5).unwrap();
    let h = db.get_hash_cache(hello.id).unwrap().unwrap();
    assert_eq!(h.sha256, sha);
    assert_eq!(h.sha1, sha1);
    assert_eq!(h.md5, md5);
    assert_eq!(h.size, hello.size);
    let hello2 = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
    assert_eq!(hello2.crtime, hello.crtime);
    assert_eq!(hello2.atime, hello.atime);
    assert_eq!(hello2.ctime, hello.ctime);
    db.clear_volume_nodes(vol.id).unwrap();
    assert!(db.get_hash_cache(hello.id).unwrap().is_none());
}

// ---------------- M7: strings, archive, OOXML documents ----------------

#[test]
fn m7_strings_ascii_utf16_and_limits() {
    let mut b = Vec::new();
    b.extend_from_slice(b"\x00\x01hello ascii\x00");
    b.extend_from_slice(b"junk");
    // UTF-16LE "secretle" (8 chars)
    for u in "secretle".encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    b.extend_from_slice(b"\x00\xff");
    // UTF-16BE "bigend" (6 chars)
    for u in "bigend".encode_utf16() {
        b.extend_from_slice(&u.to_be_bytes());
    }
    b.extend_from_slice(b"\x00\x00");
    let res = inspect::extract_strings(&b, 4, 100, b.len());
    let texts: Vec<&str> = res.strings.iter().map(|s| s.text.as_str()).collect();
    assert!(texts.contains(&"hello ascii"), "texts: {texts:?}");
    assert!(texts.contains(&"secretle"), "texts: {texts:?}");
    assert!(texts.contains(&"bigend"), "texts: {texts:?}");
    assert!(res.strings.iter().any(|s| s.encoding == "utf-16le" && s.text == "secretle"));
    assert!(res.strings.iter().any(|s| s.encoding == "utf-16be" && s.text == "bigend"));
    assert!(res.strings.iter().any(|s| s.encoding == "ascii" && s.text == "hello ascii"));
    let first = res.strings.iter().find(|s| s.text == "hello ascii").unwrap();
    assert_eq!(first.offset, 2);
    assert!(!res.truncated);

    // Limit: count and min length.
    let res = inspect::extract_strings(&b, 8, 100, b.len());
    assert!(res.strings.iter().all(|s| s.text.len() >= 8));
    let res = inspect::extract_strings(&b, 4, 1, b.len());
    assert_eq!(res.strings.len(), 1);
    assert!(res.truncated);
    let res = inspect::extract_strings(&b, 4, 100, 8);
    assert!(res.truncated);
    assert_eq!(res.scanned_bytes, 8);
}

#[test]
fn m7_archive_zip_tar_gz_xz_zstd_and_guards() {
    // ZIP
    let zip = make_zip(&[
        ("dir/", b""),
        ("dir/hello.txt", b"hello zip\n"),
        ("big.bin", &vec![b'A'; 4096]),
    ]);
    let a = archive::open_archive("test.zip", &zip).unwrap();
    assert_eq!(a.format, "zip");
    assert_eq!(a.entries.len(), 3);
    assert!(a.entries[0].is_dir);
    let idx = a.entries.iter().position(|e| e.name == "dir/hello.txt").unwrap();
    assert_eq!(a.extract(idx, 1024).unwrap(), b"hello zip\n");
    let big = a.entries.iter().position(|e| e.name == "big.bin").unwrap();
    assert!(a.extract(big, 100).is_err(), "extraction limit must reject");
    assert_eq!(a.extract(big, 10_000).unwrap().len(), 4096);

    // TAR
    let tar = make_tar(&[("a.txt", b"hello tar\n"), ("sub/b.txt", b"nested\n")]);
    let a = archive::open_archive("test.tar", &tar).unwrap();
    assert_eq!(a.format, "tar");
    assert_eq!(a.entries.len(), 2);
    let i = a.entries.iter().position(|e| e.name == "sub/b.txt").unwrap();
    assert_eq!(a.extract(i, 1024).unwrap(), b"nested\n");

    let hex = |s: &str| -> Vec<u8> {
        s.as_bytes()
            .chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect()
    };

    // gzip single member (precomputed gzip of "hello gz\n")
    let gz = hex("1f8b08008ba0276b02ffcb48cdc9c95748afe20200189a546909000000");
    let a = archive::open_archive("hello.txt.gz", &gz).unwrap();
    assert_eq!(a.format, "gzip");
    assert_eq!(a.entries.len(), 1);
    assert_eq!(a.entries[0].name, "hello.txt");
    assert_eq!(a.extract(0, 1024).unwrap(), b"hello gz\n");

    // xz single member (precomputed xz of "hello xz\n")
    let xz = hex("fd377a585a000004e6d6b4460200210116000000742fe5a301000868656c6c6f20787a0a00000000c1493afa6352145a000121096c18c5d51fb6f37d010000000004595a");
    let a = archive::open_archive("hello.txt.xz", &xz).unwrap();
    assert_eq!(a.format, "xz");
    assert_eq!(a.extract(0, 1024).unwrap(), b"hello xz\n");

    // zstd single member (precomputed zstd of "hello zstd\n")
    let zst = hex("28b52ffd045859000068656c6c6f207a7374640a6c57f951");
    let a = archive::open_archive("hello.txt.zst", &zst).unwrap();
    assert_eq!(a.format, "zstd");
    assert_eq!(a.extract(0, 1024).unwrap(), b"hello zstd\n");

    // Compressed tar (gzip wrapper around tar) lists tar members.
    let tar_gz = {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut e = GzEncoder::new(Vec::new(), Compression::default());
        e.write_all(&tar).unwrap();
        e.finish().unwrap()
    };
    let a = archive::open_archive("bundle.tar.gz", &tar_gz).unwrap();
    assert_eq!(a.format, "tar.gz");
    assert_eq!(a.entries.len(), 2);

    // Unsupported formats give clear errors.
    let err = |name: &str, data: &[u8]| -> String {
        match archive::open_archive(name, data) {
            Ok(_) => panic!("{name} should not open"),
            Err(e) => e.to_string(),
        }
    };
    let msg = err("x.7z", b"7z\xbc\xaf\x27\x1c....");
    assert!(msg.contains("7z"), "err: {msg}");
    let msg = err("x.rar", b"Rar!\x1a\x07\x00....");
    assert!(msg.contains("RAR"), "err: {msg}");
    let msg = err("x.zip", b"not an archive");
    assert!(msg.contains("ZIP"), "err: {msg}");
    let msg = err("x.bin", b"not an archive");
    assert!(msg.contains("unsupported"), "err: {msg}");
}

#[test]
fn m7_ooxml_docx_xlsx_pptx_and_legacy() {
    let docx = make_zip(&[
        (
            "word/document.xml",
            b"<w:document><w:body><w:p><w:r><w:t>Hello docx</w:t></w:r></w:p><w:p><w:r><w:t>Second line</w:t></w:r></w:p></w:body></w:document>",
        ),
        ("word/media/image1.png", b"\x89PNG"),
    ]);
    match parse_document("a.docx", &docx) {
        DocumentView::Docx { paragraphs, images, .. } => {
            assert_eq!(paragraphs, vec!["Hello docx", "Second line"]);
            assert_eq!(images, vec!["word/media/image1.png"]);
        }
        other => panic!("unexpected: {other:?}"),
    }

    let xlsx = make_zip(&[
        (
            "xl/workbook.xml",
            b"<workbook><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            b"<Relationships><Relationship Id=\"rId1\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
        ),
        (
            "xl/sharedStrings.xml",
            b"<sst><si><t>Alpha</t></si><si><t>Beta</t></si></sst>",
        ),
        (
            "xl/worksheets/sheet1.xml",
            b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c></row><row r=\"2\"><c r=\"A2\"><v>42</v></c></row></sheetData></worksheet>",
        ),
    ]);
    match parse_document("book.xlsx", &xlsx) {
        DocumentView::Xlsx { sheets } => {
            assert_eq!(sheets.len(), 1);
            assert_eq!(sheets[0].name, "Data");
            assert_eq!(sheets[0].rows[0], vec!["Alpha", "Beta"]);
            assert_eq!(sheets[0].rows[1], vec!["42"]);
        }
        other => panic!("unexpected: {other:?}"),
    }

    let pptx = make_zip(&[
        ("ppt/presentation.xml", b"<presentation/>"),
        (
            "ppt/slides/slide1.xml",
            b"<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Slide one</a:t></a:r></a:p><a:p><a:r><a:t>More text</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>",
        ),
    ]);
    match parse_document("deck.pptx", &pptx) {
        DocumentView::Pptx { slides } => {
            assert_eq!(slides.len(), 1);
            assert_eq!(slides[0].text, "Slide one\nMore text");
        }
        other => panic!("unexpected: {other:?}"),
    }

    // Legacy binary formats return a clear unsupported message.
    let ole = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest";
    match parse_document("old.doc", ole) {
        DocumentView::Unsupported { message } => assert!(message.contains("Legacy")),
        other => panic!("unexpected: {other:?}"),
    }
}
