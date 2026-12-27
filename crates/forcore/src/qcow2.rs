//! Native read-only QCOW2 reader (version 2 and 3, standard clusters).
//!
//! Supports unallocated, zero, and normal clusters. Compressed clusters,
//! backing files, encryption, external data files, and extended L2 entries
//! fall back to Sleuth Kit (the image opens as Unsupported and the server
//! uses the TSK path).

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Mutex;

const OFFSET_MASK: u64 = 0x00ff_ffff_ffff_fe00;
const COPIED: u64 = 1 << 63;
const COMPRESSED: u64 = 1 << 62;
const ZERO_FLAG: u64 = 1;

pub struct Qcow2 {
    file: File,
    pub size: u64,
    cluster_bits: u32,
    cluster_size: u64,
    l2_entries: u64,
    l1_table: Vec<u64>,
    l2_cache: Mutex<HashMap<u64, Vec<u64>>>,
}

impl Qcow2 {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut hdr = [0u8; 104];
        crate::io::read_exact_at(&file, &mut hdr, 0)?;
        if &hdr[..4] != b"QFI\xfb" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a qcow2 image"));
        }
        let version = u32::from_be_bytes(hdr[4..8].try_into().unwrap());
        if version != 2 && version != 3 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("qcow2 version {version} is not supported"),
            ));
        }
        let backing_off = u64::from_be_bytes(hdr[8..16].try_into().unwrap());
        let backing_size = u32::from_be_bytes(hdr[16..20].try_into().unwrap());
        if backing_off != 0 || backing_size != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "qcow2 backing files are not supported by the native reader",
            ));
        }
        let cluster_bits = u32::from_be_bytes(hdr[20..24].try_into().unwrap());
        if !(9..=21).contains(&cluster_bits) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "qcow2 cluster_bits is invalid",
            ));
        }
        let cluster_size = 1u64 << cluster_bits;
        let size = u64::from_be_bytes(hdr[24..32].try_into().unwrap());
        let crypt = u32::from_be_bytes(hdr[32..36].try_into().unwrap());
        if crypt != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "qcow2 encryption is not supported by the native reader",
            ));
        }
        let l1_size = u32::from_be_bytes(hdr[36..40].try_into().unwrap()) as u64;
        let l1_off = u64::from_be_bytes(hdr[40..48].try_into().unwrap());
        if l1_size == 0 || l1_size > (1 << 24) || l1_off == 0 || size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "qcow2 header fields are invalid",
            ));
        }
        if version == 3 {
            let incompatible = u64::from_be_bytes(hdr[72..80].try_into().unwrap());
            // bit 2 external data file, bit 3 compression type, bit 4 extended L2.
            if incompatible & ((1 << 2) | (1 << 3) | (1 << 4)) != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "qcow2 incompatible feature is not supported by the native reader",
                ));
            }
        }
        // L1 table must fit a sane allocation.
        let mut l1_raw = vec![0u8; l1_size as usize * 8];
        crate::io::read_exact_at(&file, &mut l1_raw, l1_off)?;
        let mut l1_table = Vec::with_capacity(l1_size as usize);
        for c in l1_raw.chunks_exact(8) {
            l1_table.push(u64::from_be_bytes(c.try_into().unwrap()));
        }
        let l2_entries = cluster_size / 8;
        // Reject images whose L1 table cannot cover the virtual size.
        let need_l1 = (size.div_ceil(cluster_size).div_ceil(l2_entries)).max(1);
        if l1_size < need_l1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "qcow2 L1 table is smaller than the virtual size",
            ));
        }
        Ok(Self {
            file,
            size,
            cluster_bits,
            cluster_size,
            l2_entries,
            l1_table,
            l2_cache: Mutex::new(HashMap::new()),
        })
    }

    fn l2_table(&self, l2_off: u64) -> io::Result<Vec<u64>> {
        if let Some(t) = self.l2_cache.lock().unwrap().get(&l2_off) {
            return Ok(t.clone());
        }
        let mut raw = vec![0u8; self.cluster_size as usize];
        crate::io::read_exact_at(&self.file, &mut raw, l2_off)?;
        let mut table = Vec::with_capacity(self.l2_entries as usize);
        for c in raw.chunks_exact(8) {
            table.push(u64::from_be_bytes(c.try_into().unwrap()));
        }
        self.l2_cache.lock().unwrap().insert(l2_off, table.clone());
        Ok(table)
    }

    /// Returns (host offset, is_zero, is_compressed) for a cluster index.
    fn map_cluster(&self, cluster_idx: u64) -> io::Result<(u64, bool, bool)> {
        let l1_idx = cluster_idx / self.l2_entries;
        let l2_idx = (cluster_idx % self.l2_entries) as usize;
        let l1_entry = match self.l1_table.get(l1_idx as usize) {
            Some(&e) => e,
            None => return Ok((0, true, false)),
        };
        if l1_entry & ! (COPIED | OFFSET_MASK) == 0 && l1_entry & OFFSET_MASK == 0 {
            return Ok((0, true, false));
        }
        let l2_off = l1_entry & OFFSET_MASK;
        if l2_off == 0 {
            return Ok((0, true, false));
        }
        let table = self.l2_table(l2_off)?;
        let l2_entry = match table.get(l2_idx) {
            Some(&e) => e,
            None => return Ok((0, true, false)),
        };
        if l2_entry == 0 {
            return Ok((0, true, false));
        }
        if l2_entry & COPIED == 0 && l2_entry & COMPRESSED != 0 {
            return Ok((0, false, true));
        }
        if l2_entry & COPIED == 0 && l2_entry & ZERO_FLAG != 0 {
            return Ok((0, true, false));
        }
        let off = l2_entry & OFFSET_MASK;
        if off == 0 {
            return Ok((0, true, false));
        }
        Ok((off, false, false))
    }

    pub fn cluster_bits(&self) -> u32 {
        self.cluster_bits
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if off >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let total = (self.size - off).min(buf.len() as u64) as usize;
        let mut done = 0usize;
        while done < total {
            let pos = off + done as u64;
            let cluster_idx = pos / self.cluster_size;
            let within = (pos % self.cluster_size) as usize;
            let n = ((self.cluster_size as usize) - within).min(total - done);
            let (host, zero, compressed) = self.map_cluster(cluster_idx)?;
            if compressed {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "qcow2 compressed clusters are not supported by the native reader",
                ));
            }
            if zero {
                buf[done..done + n].fill(0);
            } else {
                crate::io::read_exact_at(&self.file, &mut buf[done..done + n], host + within as u64)?;
            }
            done += n;
        }
        Ok(total)
    }
}
