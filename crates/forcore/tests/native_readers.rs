//! Verifikasi reader native VDI / VMDK terhadap raw yang menjadi sumbernya.
//!
//! Fixture dibuat dengan `qemu-img` (kalau tidak ada, test dilewati).

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use forcore::Image;

fn have_qemu_img() -> bool {
    Command::new("qemu-img")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_native_{}_{}", tag, std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Data deterministik: campuran blok berisi dan blok nol (supaya sparse).
fn make_raw(path: &std::path::Path, size: usize) {
    let mut f = File::create(path).unwrap();
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut block = vec![0u8; 64 * 1024];
    let total_blocks = size / block.len();
    for i in 0..total_blocks {
        if i % 5 == 0 {
            // blok nol -> sparse di VDI/VMDK
            block.iter_mut().for_each(|b| *b = 0);
        } else {
            for b in block.iter_mut() {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *b = (state >> 33) as u8;
            }
            // isi penanda di awal blok supaya offset salah cepat ketahuan
            let tag = (i as u32).to_le_bytes();
            block[..4].copy_from_slice(&tag);
        }
        f.write_all(&block).unwrap();
    }
}

fn convert(raw: &std::path::Path, out: &std::path::Path, opts: &[&str]) {
    let mut c = Command::new("qemu-img");
    c.arg("convert").arg("-O").arg(opts[0]);
    if opts.len() > 1 {
        c.arg("-o").arg(opts[1]);
    }
    c.arg(raw).arg(out);
    let o = c.output().expect("qemu-img");
    assert!(
        o.status.success(),
        "qemu-img gagal: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn compare_with_raw(raw: &std::path::Path, other: &std::path::Path) {
    let r = Image::open(raw).unwrap();
    let o = Image::open(other).unwrap();
    assert_eq!(o.size, r.size, "ukuran virtual berbeda untuk {}", other.display());
    assert!(
        o.native_readable(),
        "reader native harusnya aktif untuk {} (format {:?})",
        other.display(),
        o.format
    );

    let mut buf_r = vec![0u8; 3 * 1024 * 1024 + 7];
    let mut buf_o = vec![0u8; buf_r.len()];
    let mut off = 0u64;
    while off < r.size {
        let n = ((r.size - off) as usize).min(buf_r.len());
        let nr = r.read_at(off, &mut buf_r[..n]).unwrap();
        let no = o.read_at(off, &mut buf_o[..n]).unwrap();
        assert_eq!(nr, no, "jumlah byte beda di offset {off}");
        assert!(
            buf_r[..nr] == buf_o[..no],
            "isi berbeda di offset {off} untuk {}",
            other.display()
        );
        off += nr as u64;
    }
}

#[test]
fn vdi_matches_raw() {
    if !have_qemu_img() {
        eprintln!("qemu-img tidak ada, skip");
        return;
    }
    let d = tmpdir("vdi");
    let raw = d.join("disk.raw");
    make_raw(&raw, 8 * 1024 * 1024);
    let vdi = d.join("disk.vdi");
    convert(&raw, &vdi, &["vdi"]);
    compare_with_raw(&raw, &vdi);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn vmdk_monolithic_sparse_matches_raw() {
    if !have_qemu_img() {
        return;
    }
    let d = tmpdir("vmdk_s");
    let raw = d.join("disk.raw");
    make_raw(&raw, 8 * 1024 * 1024);
    let vmdk = d.join("disk.vmdk");
    convert(&raw, &vmdk, &["vmdk", "subformat=monolithicSparse"]);
    compare_with_raw(&raw, &vmdk);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn vmdk_descriptor_flat_matches_raw() {
    if !have_qemu_img() {
        return;
    }
    let d = tmpdir("vmdk_f");
    let raw = d.join("disk.raw");
    make_raw(&raw, 8 * 1024 * 1024);
    let vmdk = d.join("disk.vmdk");
    convert(&raw, &vmdk, &["vmdk", "subformat=monolithicFlat"]);
    compare_with_raw(&raw, &vmdk);
    std::fs::remove_dir_all(&d).ok();
}
