//! Reader native VirtualBox VDI (dynamic & static).
//!
//! Layout header 512 byte (little-endian, packed):
//!   0x040 u32 signature   0xBEDA107F
//!   0x044 u32 version     0x00010001
//!   0x048 u32 header_size 0x180
//!   0x04C u32 image_type  1=dynamic, 2=static
//!   0x154 u32 offset_bmap
//!   0x158 u32 offset_data
//!   0x168 u32 sector_size (512)
//!   0x170 u64 disk_size
//!   0x178 u32 block_size  (1 MiB)
//!   0x180 u32 blocks_in_image
//!   0x184 u32 blocks_allocated
//!
//! Block map: array u32 per block; nilai < 0xFFFFFFFE menunjuk indeks blok
//! data di `offset_data + entry * block_size`. 0xFFFFFFFF = belum dialokasi
//! (baca sebagai nol), 0xFFFFFFFE = sudah di-discard (nol).
//!
//! Tidak butuh root, tidak butuh qemu-img, tidak ada konversi.

use std::fs::File;
use std::io;
use std::path::Path;

const SIGNATURE: u32 = 0xBEDA_107F;
const UNALLOCATED: u32 = 0xFFFF_FFFF;
const DISCARDED: u32 = 0xFFFF_FFFE;

pub struct Vdi {
    file: File,
    pub disk_size: u64,
    block_size: u64,
    offset_data: u64,
    bmap: Vec<u32>,
    pub image_type: u32,
    pub blocks_allocated: u32,
}

impl Vdi {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut hdr = [0u8; 512];
        crate::io::read_exact_at(&file, &mut hdr, 0)?;

        let sig = u32::from_le_bytes(hdr[0x40..0x44].try_into().unwrap());
        if sig != SIGNATURE {
            return Err(io::Error::new(io::ErrorKind::InvalidData,                 "not a VDI: bad signature"));
        }
        let version = u32::from_le_bytes(hdr[0x44..0x48].try_into().unwrap());
        if version != 0x0001_0001 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("VDI version 0x{version:08x} is not supported"),
            ));
        }
        let image_type = u32::from_le_bytes(hdr[0x4C..0x50].try_into().unwrap());
        let offset_bmap = u32::from_le_bytes(hdr[0x154..0x158].try_into().unwrap()) as u64;
        let offset_data = u32::from_le_bytes(hdr[0x158..0x15C].try_into().unwrap()) as u64;
        let sector_size = u32::from_le_bytes(hdr[0x168..0x16C].try_into().unwrap());
        if sector_size != 512 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VDI sector_size is not 512"));
        }
        let disk_size = u64::from_le_bytes(hdr[0x170..0x178].try_into().unwrap());
        let block_size = u32::from_le_bytes(hdr[0x178..0x17C].try_into().unwrap()) as u64;
        let blocks_in_image = u32::from_le_bytes(hdr[0x180..0x184].try_into().unwrap());
        let blocks_allocated = u32::from_le_bytes(hdr[0x184..0x188].try_into().unwrap());

        if block_size == 0 || block_size % 512 != 0 || block_size > (1 << 30) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VDI block_size is invalid"));
        }
        if blocks_in_image as u64 * block_size < disk_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "VDI: block map is smaller than the disk size",
            ));
        }
        // 40 GB -> ~40k entri. Batasi 16 juta entri (64 MB) untuk file korup.
        if blocks_in_image > 16_777_216 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VDI: blocks_in_image terlalu besar"));
        }

        let mut raw = vec![0u8; blocks_in_image as usize * 4];
        crate::io::read_exact_at(&file, &mut raw, offset_bmap)?;
        let mut bmap = Vec::with_capacity(blocks_in_image as usize);
        for c in raw.chunks_exact(4) {
            bmap.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
        }

        Ok(Self {
            file,
            disk_size,
            block_size,
            offset_data,
            bmap,
            image_type,
            blocks_allocated,
        })
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if off >= self.disk_size || buf.is_empty() {
            return Ok(0);
        }
        let total = (self.disk_size - off).min(buf.len() as u64) as usize;
        let mut done = 0usize;
        while done < total {
            let pos = off + done as u64;
            let idx = (pos / self.block_size) as usize;
            let within = pos % self.block_size;
            let n = ((self.block_size - within) as usize).min(total - done);
            let entry = self.bmap.get(idx).copied().unwrap_or(UNALLOCATED);
            if entry >= DISCARDED {
                buf[done..done + n].fill(0);
            } else {
                let foff = self.offset_data + entry as u64 * self.block_size + within;
                crate::io::read_exact_at(&self.file, &mut buf[done..done + n], foff)?;
            }
            done += n;
        }
        Ok(total)
    }
}
