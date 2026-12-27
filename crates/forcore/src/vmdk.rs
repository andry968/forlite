//! Reader native VMDK: monolithicSparse (uncompressed), extent FLAT, dan
//! descriptor file multi-extent.
//!
//! Header sparse 512 byte (little-endian):
//!   0x00 "KDMV" (u32 0x564D444B)
//!   0x04 u32 version
//!   0x08 u32 flags
//!   0x0C u64 capacity          (sektor)
//!   0x14 u64 grain_size        (sektor)
//!   0x1C u64 descriptor_offset (sektor)
//!   0x24 u64 descriptor_size   (sektor)
//!   0x2C u32 num_gtes_per_gt   (biasanya 512)
//!   0x30 u64 rgd_offset        (sektor)
//!   0x38 u64 gd_offset         (sektor; 0xFFFF.. = GD di footer, streamOptimized)
//!   0x40 u64 overhead          (sektor)
//!   0x48 u8  dirty
//!   0x4D u16 compress_algorithm (0=none, 1=deflate)
//!
//! Grain directory: u32 sektor grain table per entri.
//! Grain table: u32 sektor grain data per entri.
//! Nilai 0 = sparse (baca nol); 1 = zeroed grain bila flag 0x4 aktif.

use std::fs::File;
use std::io;
use std::path::Path;

const GD_AT_END: u64 = 0xFFFF_FFFF_FFFF_FFFF;
const FLAG_ZEROED_GTE: u32 = 0x0000_0004;
const FLAG_COMPRESSED: u32 = 0x0001_0000;
const FLAG_MARKERS: u32 = 0x0002_0000;
const SECTOR: u64 = 512;

pub struct Vmdk {
    extents: Vec<Extent>,
    pub size: u64,
    pub kind: &'static str,
}

struct Extent {
    start: u64,
    len: u64,
    backing: Backing,
}

enum Backing {
    Sparse(SparseExtent),
    Raw { file: File, base: u64 },
    Zero,
}

struct SparseExtent {
    file: File,
    grain_bytes: u64,
    num_gtes: u64,
    gd_offset: u64, // byte
    zeroed_flag: bool,
    capacity: u64, // byte
}

impl Vmdk {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut head = [0u8; 64];
        let f = File::open(path)?;
        let n = crate::io::read_at(&f, &mut head, 0)?;
        if n >= 8 && &head[..8] == b"# Disk " {
            return Self::from_descriptor(path);
        }
        // Descriptor bisa diawali whitespace / komentar.
        let mut probe = [0u8; 1024];
        let pn = crate::io::read_at(&f, &mut probe, 0)?;
        let text = String::from_utf8_lossy(&probe[..pn]);
        if text.trim_start().starts_with("# Disk DescriptorFile") {
            return Self::from_descriptor(path);
        }
        drop(f);
        Self::from_sparse(path)
    }

    fn from_sparse(path: &Path) -> io::Result<Self> {
        let sp = SparseExtent::open(path)?;
        let size = sp.capacity_bytes();
        Ok(Self {
            extents: vec![Extent {
                start: 0,
                len: size,
                backing: Backing::Sparse(sp),
            }],
            size,
            kind: "monolithicSparse",
        })
    }

    fn from_descriptor(path: &Path) -> io::Result<Self> {
        let text = std::fs::read(path)?;
        let text = String::from_utf8_lossy(&text);
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let mut extents = Vec::new();
        let mut start = 0u64;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 4 {
                continue;
            }
            let access = parts[0];
            if !matches!(access, "RW" | "RDONLY" | "NOACCESS") {
                continue;
            }
            let sectors: u64 = match parts[1].parse() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let kind = parts[2];
            let len = sectors * SECTOR;
            let backing = match kind {
                "ZERO" => Backing::Zero,
                "FLAT" | "VMFS" | "VMFSRAW" => {
                    let name = parts[3].trim_matches('"');
                    let f = File::open(dir.join(name))?;
                    let off_sectors: u64 = parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
                    Backing::Raw {
                        file: f,
                        base: off_sectors * SECTOR,
                    }
                }
                "SPARSE" => {
                    let name = parts[3].trim_matches('"');
                    let sp = SparseExtent::open(&dir.join(name))?;
                    Backing::Sparse(sp)
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!("unsupported VMDK extent type: {kind}"),
                    ))
                }
            };
            extents.push(Extent {
                start,
                len,
                backing,
            });
            start += len;
        }
        if extents.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "VMDK descriptor has no readable extent",
            ));
        }
        Ok(Self {
            extents,
            size: start,
            kind: "descriptor",
        })
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if off >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let total = (self.size - off).min(buf.len() as u64) as usize;
        let mut done = 0usize;
        while done < total {
            let pos = off + done as u64;
            let ext = self
                .extents
                .iter()
                .find(|e| pos >= e.start && pos < e.start + e.len);
            let Some(ext) = ext else {
                // Celah antar extent: nol.
                buf[done..].fill(0);
                return Ok(total);
            };
            let in_ext = pos - ext.start;
            let n = ((ext.len - in_ext) as usize).min(total - done);
            match &ext.backing {
                Backing::Zero => buf[done..done + n].fill(0),
                Backing::Raw { file, base } => {
                    crate::io::read_exact_at(file, &mut buf[done..done + n], base + in_ext)?;
                }
                Backing::Sparse(sp) => {
                    sp.read_at(in_ext, &mut buf[done..done + n])?;
                }
            }
            done += n;
        }
        Ok(total)
    }
}

impl SparseExtent {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut hdr = [0u8; 512];
        crate::io::read_exact_at(&file, &mut hdr, 0)?;
        if &hdr[..4] != b"KDMV" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not a sparse VMDK: {}", path.display()),
            ));
        }
        let flags = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let capacity = u64::from_le_bytes(hdr[12..20].try_into().unwrap()).saturating_mul(SECTOR);
        let grain_size = u64::from_le_bytes(hdr[20..28].try_into().unwrap());
        let num_gtes = u32::from_le_bytes(hdr[44..48].try_into().unwrap()) as u64;
        let mut gd_sectors = u64::from_le_bytes(hdr[56..64].try_into().unwrap());
        let comp = u16::from_le_bytes(hdr[77..79].try_into().unwrap());

        if flags & FLAG_COMPRESSED != 0 || flags & FLAG_MARKERS != 0 || comp != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "VMDK streamOptimized/compressed is not supported by the native reader yet",
            ));
        }
        if grain_size == 0 || num_gtes == 0 || num_gtes > 1_000_000 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VMDK: invalid grain geometry"));
        }
        if gd_sectors == GD_AT_END {
            // Footer: 1024 byte dari akhir file.
            let flen = file.metadata()?.len();
            if flen < 1024 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "VMDK terlalu kecil"));
            }
            let mut footer = [0u8; 512];
            crate::io::read_exact_at(&file, &mut footer, flen - 1024)?;
            if &footer[..4] != b"KDMV" {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "footer VMDK tidak valid"));
            }
            gd_sectors = u64::from_le_bytes(footer[56..64].try_into().unwrap());
        }
        if gd_sectors == 0 || gd_sectors == GD_AT_END {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VMDK: grain directory tidak ada"));
        }

        Ok(Self {
            file,
            grain_bytes: grain_size * SECTOR,
            num_gtes,
            gd_offset: gd_sectors * SECTOR,
            zeroed_flag: flags & FLAG_ZEROED_GTE != 0,
            capacity,
        })
    }

    fn capacity_bytes(&self) -> u64 {
        self.capacity
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let pos = off + done as u64;
            let grain = pos / self.grain_bytes;
            let within = pos % self.grain_bytes;
            let n = ((self.grain_bytes - within) as usize).min(buf.len() - done);
            let gt_idx = grain / self.num_gtes;
            let gte_idx = grain % self.num_gtes;
            let gde = self.read_u32(self.gd_offset + gt_idx * 4)?;
            if gde == 0 || (self.zeroed_flag && gde == 1) {
                buf[done..done + n].fill(0);
            } else {
                let gte = self.read_u32(gde as u64 * SECTOR + gte_idx * 4)?;
                if gte == 0 || (self.zeroed_flag && gte == 1) {
                    buf[done..done + n].fill(0);
                } else {
                    crate::io::read_exact_at(
                        &self.file,
                        &mut buf[done..done + n],
                        gte as u64 * SECTOR + within,
                    )?;
                }
            }
            done += n;
        }
        Ok(())
    }

    fn read_u32(&self, off: u64) -> io::Result<u32> {
        let mut b = [0u8; 4];
        crate::io::read_exact_at(&self.file, &mut b, off)?;
        Ok(u32::from_le_bytes(b))
    }
}
