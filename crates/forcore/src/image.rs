//! Abstraksi sumber evidence: membuka file image dan membaca byte mentah.
//!
//! Semua pembacaan lewat `read_at(offset, buf)` supaya bisa di-compose
//! (partisi -> fs -> file di dalam fs -> container di dalam file) tanpa peduli
//! format pembungkusnya.
//!
//! Reader native: raw, VDI, VMDK (monolithicSparse tanpa kompresi / descriptor
//! dengan extent FLAT & SPARSE / ZERO). Format lain jatuh ke jalur Sleuth Kit.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::qcow2::Qcow2;
use crate::vdi::Vdi;
use crate::vmdk::Vmdk;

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

    /// Format yang bisa dibaca Sleuth Kit tanpa konversi ke raw.
    pub fn tsk_readable(self) -> bool {
        matches!(
            self,
            Format::Raw | Format::Ewf | Format::Vmdk | Format::Qcow2 | Format::Vhdx
        )
    }
}

pub fn detect_format(path: &Path) -> Result<Format> {
    let f = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut head = [0u8; 1024];
    let n = f.read_at(&mut head, 0)?;
    if n < 8 {
        bail!("file is too small or empty: {}", path.display());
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
    // VMDK descriptor (text) untuk image multi-extent.
    let probe = &b[..b.len().min(1024)];
    if let Ok(s) = std::str::from_utf8(probe) {
        let t = s.trim_start();
        if t.starts_with("# Disk DescriptorFile") || t.starts_with("version=") && t.contains("createType=") {
            return Format::Vmdk;
        }
    }
    Format::Raw
}

enum Backend {
    Raw(File),
    Vdi(Vdi),
    Vmdk(Vmdk),
    Qcow2(Qcow2),
    Unsupported(Format),
}

pub struct Image {
    pub path: PathBuf,
    pub format: Format,
    /// Ukuran logis (virtual disk). Ini yang dipakai untuk offset partisi.
    pub size: u64,
    /// Ukuran file fisik di disk.
    pub file_size: u64,
    backend: Backend,
}

impl Image {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path)?;
        let meta = file.metadata()?;
        if meta.is_dir() {
            bail!(
                "{} is a directory. Add it as a folder source, not an image.",
                path.display()
            );
        }
        let file_size = meta.len();
        let format = detect_format(&path)?;

        let (backend, size) = match format {
            Format::Raw => (Backend::Raw(file), file_size),
            Format::Vdi => match Vdi::open(&path) {
                Ok(v) => {
                    let s = v.disk_size;
                    (Backend::Vdi(v), s)
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    (Backend::Unsupported(format), file_size)
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("failed to read VDI {}", path.display()))
                }
            },
            Format::Vmdk => match Vmdk::open(&path) {
                Ok(v) => {
                    let s = v.size;
                    (Backend::Vmdk(v), s)
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    (Backend::Unsupported(format), file_size)
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("failed to read VMDK {}", path.display()))
                }
            },
            Format::Qcow2 => match Qcow2::open(&path) {
                Ok(v) => {
                    let s = v.size;
                    (Backend::Qcow2(v), s)
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    (Backend::Unsupported(format), file_size)
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("failed to read qcow2 {}", path.display()))
                }
            },
            other => (Backend::Unsupported(other), file_size),
        };

        Ok(Self {
            path,
            format,
            size,
            file_size,
            backend,
        })
    }

    /// True kalau `read_at` bisa dipakai (tidak jatuh ke Sleuth Kit).
    pub fn native_readable(&self) -> bool {
        !matches!(self.backend, Backend::Unsupported(_))
    }

    /// Deskripsi singkat backend untuk ditampilkan.
    pub fn backend_name(&self) -> &'static str {
        match &self.backend {
            Backend::Raw(_) => "raw",
            Backend::Vdi(_) => "vdi-native",
            Backend::Vmdk(v) => match v.kind {
                "descriptor" => "vmdk-descriptor-native",
                _ => "vmdk-sparse-native",
            },
            Backend::Qcow2(_) => "qcow2-native",
            Backend::Unsupported(_) => "tsk",
        }
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        match &self.backend {
            Backend::Raw(f) => f.read_at(buf, off),
            Backend::Vdi(v) => v.read_at(off, buf),
            Backend::Vmdk(v) => v.read_at(off, buf),
            Backend::Qcow2(v) => v.read_at(off, buf),
            Backend::Unsupported(fmt) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("native reader for format {} is not available yet", fmt.as_str()),
            )),
        }
    }
}
