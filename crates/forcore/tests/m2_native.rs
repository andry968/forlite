//! Test integrasi M2: ext4 native, squashfs, cpio/initramfs, LVM2, FTS5,
//! timeline, dan tag. Fixture dibuat dengan tool sistem yang tersedia; test
//! dilewati (skip) kalau tool tidak ada.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use forcore::db::Db;
use forcore::ops;

#[allow(unused_imports)]
use forcore::db::KIND_FILE;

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
    let d = std::env::temp_dir().join(format!("forlite_m2_{}_{}", tag, std::process::id()));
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

fn mkfs_ext4() -> Option<PathBuf> {
    which("mkfs.ext4", &["/sbin/mkfs.ext4", "/usr/sbin/mkfs.ext4"])
}

fn debugfs() -> Option<PathBuf> {
    which("debugfs", &["/sbin/debugfs", "/usr/sbin/debugfs"])
}

/// Buat image ext4 berisi tree `src`, lalu (opsional) hapus satu file via debugfs.
fn make_ext4(dir: &Path, src: &Path, size_mb: usize, remove: Option<&str>) -> Option<PathBuf> {
    let mkfs = mkfs_ext4()?;
    let img = dir.join("test.ext4");
    {
        let f = File::create(&img).unwrap();
        f.set_len((size_mb * 1024 * 1024) as u64).unwrap();
    }
    let ok = run(Command::new(&mkfs)
        .arg("-q")
        .arg("-F")
        .arg("-t")
        .arg("ext4")
        .arg("-b")
        .arg("1024")
        .arg("-L")
        .arg("TESTVOL")
        .arg("-d")
        .arg(src)
        .arg(&img));
    if !ok {
        return None;
    }
    if let Some(path) = remove {
        if let Some(dbg) = debugfs() {
            let _ = run(Command::new(dbg)
                .arg("-w")
                .arg("-R")
                .arg(format!("rm {path}"))
                .arg(&img));
        }
    }
    Some(img)
}

#[test]
fn ext4_native_index_read_fts_timeline_tags() {
    let dir = tmpdir("ext4");
    let src = dir.join("src");
    fs::create_dir_all(src.join("etc")).unwrap();
    fs::create_dir_all(src.join("dir1")).unwrap();
    fs::write(src.join("etc/secret.txt"), b"top secret config\n").unwrap();
    fs::write(src.join("dir1/a.txt"), b"hello ext4 native\n").unwrap();
    let Some(img) = make_ext4(&dir, &src, 16, Some("/etc/secret.txt")) else {
        eprintln!("skip: mkfs.ext4 tidak tersedia");
        return;
    };
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img, &case).unwrap();
    assert!(summary.logs.iter().any(|l| l.contains("ext")));

    let src_rec = db.source_by_id(1).unwrap().unwrap();
    assert!(src_rec.work_path.is_none(), "ext4 native tidak boleh membuat cache raw");
    let vols = db.volumes(1).unwrap();
    assert_eq!(vols.len(), 1);
    let vol = &vols[0];
    assert_eq!(vol.fs_type, "ext");
    assert_eq!(vol.label.as_deref(), Some("TESTVOL"));

    let a = db.find_path(vol.id, "/dir1/a.txt").unwrap().expect("a.txt");
    assert_eq!(a.kind, KIND_FILE);
    let data = ops::read_node_head(&src_rec, vol, &a, 1024).unwrap();
    assert_eq!(data, b"hello ext4 native\n");

    // File terhapus tetap ditemukan namanya dari slack dirent.
    let deleted = db
        .find_path(vol.id, "/etc/secret.txt")
        .unwrap()
        .expect("nama file terhapus pulih dari slack");
    assert!(deleted.deleted);
    let deleted_data = ops::read_node_head(&src_rec, vol, &deleted, 1024).unwrap();
    assert_eq!(deleted_data, b"top secret config\n");

    // FTS5: cari isi teks.
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("hello"), 10)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].node.path, "/dir1/a.txt");
    assert!(hits[0].snippet.to_lowercase().contains("hello"));
    let hits = db
        .search_content(Some(vol.id), &forcore::db::fts_query("secret config"), 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.path == "/etc/secret.txt"));

    // Timeline: semua entri punya mtime > 0 dan a.txt muncul.
    let tl = db
        .timeline(Some(vol.id), 0, i64::MAX / 2, false, true, 1000)
        .unwrap();
    assert!(tl.iter().any(|r| r.path == "/dir1/a.txt"));
    assert!(tl.iter().all(|r| r.mtime > 0));

    // Tag: tambah, lihat, hapus.
    let tag_id = db.add_tag(a.id, "bukti").unwrap();
    let tags = db.tags_for_node(a.id).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].label, "bukti");
    assert_eq!(db.nodes_by_tag("bukti", 10).unwrap().len(), 1);
    assert_eq!(db.remove_tag_by_id(tag_id).unwrap(), 1);
    assert!(db.tags_for_node(a.id).unwrap().is_empty());
}

fn have_mksquashfs() -> bool {
    which("mksquashfs", &["/usr/bin/mksquashfs", "/sbin/mksquashfs"]).is_some()
}

#[test]
fn squashfs_compressions_and_multiblock() {
    if !have_mksquashfs() {
        eprintln!("skip: mksquashfs tidak tersedia");
        return;
    }
    let dir = tmpdir("sqfs");
    let src = dir.join("src");
    fs::create_dir_all(src.join("deep")).unwrap();
    fs::create_dir_all(src.join("many")).unwrap();
    fs::write(src.join("hello.txt"), b"hello squashfs\n").unwrap();
    fs::write(src.join("deep/text.txt"), b"line with needle42\n".repeat(12000)).unwrap();
    for i in 0..280 {
        fs::write(src.join("many").join(format!("f{i:04}.txt")), format!("file {i}\n")).unwrap();
    }
    #[cfg(unix)]
    {
        let link = src.join("link");
        let _ = std::os::unix::fs::symlink("hello.txt", &link);
    }

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let mut source_id = 0i64;
    for comp in ["gzip", "xz", "lz4", "zstd"] {
        let out = dir.join(format!("test_{comp}.sqfs"));
        let ok = run(Command::new("mksquashfs")
            .arg(&src)
            .arg(&out)
            .arg("-noappend")
            .arg("-quiet")
            .arg("-comp")
            .arg(comp)
            .arg("-b")
            .arg("4096"));
        assert!(ok, "mksquashfs -comp {comp} gagal");
        let res = ops::add_source(&mut db, &out, &case).unwrap();
        source_id = res.source_id;
        let src_rec = db.source_by_id(source_id).unwrap().unwrap();
        let vol = &db.volumes(source_id).unwrap()[0];
        assert_eq!(vol.fs_type, "squashfs");

        let hello = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
        assert_eq!(
            ops::read_node_head(&src_rec, vol, &hello, 100).unwrap(),
            b"hello squashfs\n"
        );
        let deep = db.find_path(vol.id, "/deep/text.txt").unwrap().unwrap();
        assert_eq!(deep.size, (b"line with needle42\n".len() * 12000) as i64);
        let head = ops::read_node_head(&src_rec, vol, &deep, 5000).unwrap();
        assert_eq!(head.len(), 5000);
        assert!(head.starts_with(b"line with needle42\n"));
        let link_node = db.find_path(vol.id, "/link").unwrap().unwrap();
        assert_eq!(
            ops::read_node_head(&src_rec, vol, &link_node, 100).unwrap(),
            b"hello.txt"
        );
        let many = db.list_dir(vol.id, "/many", 500, None).unwrap();
        assert_eq!(many.len(), 280);
        assert!(db.find_path(vol.id, "/many/f0279.txt").unwrap().is_some());
        // FTS ikut mengindeks isi.
        let hits = db
            .search_content(Some(vol.id), &forcore::db::fts_query("needle42"), 5)
            .unwrap();
        assert!(hits.iter().any(|h| h.node.path == "/deep/text.txt"));
    }
    let _ = source_id;
}

#[test]
fn cpio_gzip_and_xz() {
    if which("cpio", &["/usr/bin/cpio"]).is_none() || which("gzip", &["/usr/bin/gzip"]).is_none() {
        eprintln!("skip: cpio/gzip tidak tersedia");
        return;
    }
    let dir = tmpdir("cpio");
    let src = dir.join("src");
    fs::create_dir_all(src.join("etc")).unwrap();
    fs::write(src.join("etc/passwd"), b"root:x:0:0:root:/root:/bin/sh\n").unwrap();
    fs::write(src.join("flag.txt"), b"flag{cpio_native}\n").unwrap();

    let list = "./etc\n./etc/passwd\n./flag.txt\n";
    let raw_cpio = dir.join("initramfs.cpio");
    {
        let mut child = Command::new("cpio")
            .args(["-o", "-H", "newc"])
            .current_dir(&src)
            .stdin(std::process::Stdio::piped())
            .stdout(File::create(&raw_cpio).unwrap())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(list.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let mut sources = Vec::new();
    // Mentah, gzip, dan xz.
    sources.push(raw_cpio.clone());
    {
        let gz = dir.join("initramfs.cpio.gz");
        let mut child = Command::new("gzip")
            .arg("-c")
            .arg(&raw_cpio)
            .stdout(File::create(&gz).unwrap())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        sources.push(gz);
    }
    if which("xz", &["/usr/bin/xz"]).is_some() {
        let xz = dir.join("initramfs.cpio.xz");
        let mut child = Command::new("xz")
            .arg("-c")
            .arg(&raw_cpio)
            .stdout(File::create(&xz).unwrap())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        sources.push(xz);
    }
    for path in sources {
        let res = ops::add_source(&mut db, &path, &case).unwrap();
        let src_rec = db.source_by_id(res.source_id).unwrap().unwrap();
        let vol = &db.volumes(res.source_id).unwrap()[0];
        assert_eq!(vol.fs_type, "cpio", "{}", path.display());
        let flag = db.find_path(vol.id, "/flag.txt").unwrap().unwrap();
        assert_eq!(
            ops::read_node_head(&src_rec, vol, &flag, 100).unwrap(),
            b"flag{cpio_native}\n"
        );
        assert!(db.find_path(vol.id, "/etc/passwd").unwrap().is_some());
        let hits = db
            .search_content(Some(vol.id), &forcore::db::fts_query("cpio_native"), 5)
            .unwrap();
        assert!(hits.iter().any(|h| h.node.path == "/flag.txt"));
    }
}

fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn lvm2_maps_logical_volume_to_ext4() {
    let dir = tmpdir("lvm");
    let src = dir.join("root");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("flag.txt"), b"flag{lvm_native}\n").unwrap();
    let Some(ext) = make_ext4(&dir, &src, 4, None) else {
        eprintln!("skip: mkfs.ext4 tidak tersedia");
        return;
    };
    let ext_data = fs::read(&ext).unwrap();
    let mut img = vec![0u8; 24 * 1024 * 1024];
    let pv_uuid = "PV000000000000000000000000000001";
    // Label LVM2 di sector 1 (offset 512).
    let lab = 512usize;
    img[lab..lab + 8].copy_from_slice(b"LABELONE");
    put_u64(&mut img, lab + 8, 1);
    put_u32(&mut img, lab + 20, 32);
    img[lab + 24..lab + 32].copy_from_slice(b"LVM2 001");
    let ph = lab + 32;
    img[ph..ph + 32].copy_from_slice(pv_uuid.as_bytes());
    let img_len = img.len() as u64;
    put_u64(&mut img, ph + 32, img_len);
    let mut p = ph + 40;
    // data area + terminator, metadata area + terminator
    put_u64(&mut img, p, 0x100000);
    put_u64(&mut img, p + 8, 0);
    p += 16;
    put_u64(&mut img, p, 0);
    put_u64(&mut img, p + 8, 0);
    p += 16;
    put_u64(&mut img, p, 0x1000);
    put_u64(&mut img, p + 8, 0x100000);
    p += 16;
    put_u64(&mut img, p, 0);
    put_u64(&mut img, p + 8, 0);

    let meta = format!(
        r#"vg0 {{
id = "VGID0000-0000-0000-0000-000000000001"
seqno = 1
format = "lvm2"
status = ["RESIZEABLE", "READ", "WRITE"]
extent_size = 8192
max_lv = 0
max_pv = 0
metadata_copies = 0
physical_volumes {{
{pv_uuid} {{
id = "{pv_uuid}"
device = "/dev/sda1"
status = ["ALLOCATABLE"]
flags = []
dev_size = 24576
pe_start = 2048
pe_count = 5
}}
}}
logical_volumes {{
lv0 {{
id = "LV000000-0000-0000-0000-000000000001"
status = ["READ", "WRITE", "VISIBLE"]
flags = []
segment_count = 1
segment1 {{
start_extent = 0
extent_count = 1
type = "striped"
stripe_count = 1
stripes = [
"{pv_uuid}",
0
]
}}
}}
}}
}}
"#
    );
    let mda = 0x1000usize;
    let mut mh = vec![0u8; 512];
    mh[4..20].copy_from_slice(b" LVM2 x[5A%r0N*>");
    put_u32(&mut mh, 20, 1);
    put_u64(&mut mh, 24, mda as u64);
    put_u64(&mut mh, 32, 0x100000);
    put_u64(&mut mh, 40, 512);
    put_u64(&mut mh, 48, meta.len() as u64);
    put_u32(&mut mh, 60, 0);
    img[mda..mda + 512].copy_from_slice(&mh);
    img[mda + 512..mda + 512 + meta.len()].copy_from_slice(meta.as_bytes());
    let pe_start = 2048 * 512;
    img[pe_start..pe_start + ext_data.len()].copy_from_slice(&ext_data);

    let lvm_img = dir.join("lvm.img");
    fs::write(&lvm_img, &img).unwrap();
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &lvm_img, &case).unwrap();
    assert!(summary.logs.iter().any(|l| l.contains("lvm") && l.contains("vg0/lv0")));
    let src_rec = db.source_by_id(1).unwrap().unwrap();
    let vols = db.volumes(1).unwrap();
    let vol = vols
        .iter()
        .find(|v| v.fs_type == "ext")
        .expect("LV ext4 terdeteksi");
    assert_eq!(vol.name.as_deref(), Some("vg0/lv0"));
    assert_eq!(vol.label.as_deref(), Some("TESTVOL"));
    let flag = db.find_path(vol.id, "/flag.txt").unwrap().unwrap();
    assert_eq!(
        ops::read_node_head(&src_rec, vol, &flag, 100).unwrap(),
        b"flag{lvm_native}\n"
    );
}
