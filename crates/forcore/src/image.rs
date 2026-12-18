//! Abstraksi sumber evidence: membuka file image dan membaca byte mentah.
//!
//! Desain: semua pembacaan lewat `read_at(offset, buf)` supaya nanti bisa
//! di-compose (partisi -> fs -> file di dalam fs -> container di dalam file)
//! tanpa peduli format pembungkusnya.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Raw,
    Ewf,
    Vmdk,
    Vdi,
    Qcow2,
    Vhdx,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Raw => "raw",
            Format::Ewf => "ewf",
            Format::Vmdk => "vmdk",
            Format::Vdi => "vdi",
            Format::Qcow2 => "qcow2",
            Format::Vhdx => "vhdx",
        }
    }

    /// Format yang bisa dibaca langsung oleh reader native kita (M0: raw saja).
    pub fn native_readable(self) -> bool {
        matches!(self, Format::Raw)
    }

    /// Format yang bisa dibaca Sleuth Kit tanpa konversi ke raw.
    pub fn tsk_readable(self) -> bool {
        matches!(
            self,
            Format::Raw | Format::Ewf | Format::Vmdk | Format::Qcow2 | Format::Vhdx
        )
    }
}

pub fn detect_format(path: &Path) -> Result<Format> {
    let f = File::open(path).with_context(|| format!("tidak bisa membuka {}", path.display()))?;
    let mut head = [0u8; 512];
    let n = f.read_at(&mut head, 0)?;
    if n < 8 {
        bail!("file terlalu kecil atau kosong: {}", path.display());
    }
    Ok(detect_from_bytes(&head[..n]))
}

pub fn detect_from_bytes(b: &[u8]) -> Format {
    if b.len() >= 8 && b[..8] == [0x45, 0x56, 0x46, 0x09, 0x0d, 0x0a, 0xff, 0x00] {
        return Format::Ewf;
    }
    if b.starts_with(b"QFI\xfb") {
        return Format::Qcow2;
    }
    if b.starts_with(b"KDMV") {
        return Format::Vmdk;
    }
    if b.starts_with(b"vhdxfile") {
        return Format::Vhdx;
    }
    // VDI: signature 0xBEDA107F (little endian) di offset 0x40.
    if b.len() >= 68 && b[64..68] == [0x7f, 0x10, 0xda, 0xbe] {
        return Format::Vdi;
    }
    Format::Raw
}

pub struct Image {
    pub path: PathBuf,
    pub format: Format,
    pub size: u64,
    file: File,
}

impl Image {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path)?;
        let meta = file.metadata()?;
        if meta.is_dir() {
            bail!(
                "{} adalah direktori. Tambahkan sebagai source folder, bukan image.",
                path.display()
            );
        }
        let format = detect_format(&path)?;
        Ok(Self {
            path,
            format,
            size: meta.len(),
            file,
        })
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if !self.format.native_readable() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "reader native untuk format {} belum tersedia (pakai jalur Sleuth Kit)",
                    self.format.as_str()
                ),
            ));
        }
        self.file.read_at(buf, off)
    }
}
