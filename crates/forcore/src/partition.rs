//! Deteksi tabel partisi (MBR / GPT) tanpa bantuan library eksternal.
//!
//! Kalau tidak ada tabel partisi yang valid, seluruh file dianggap satu volume
//! (kasus umum CTF: `mkfs.ext4` langsung pada file).

use anyhow::Result;

use crate::image::Image;

#[derive(Debug, Clone)]
pub struct Volume {
    pub index: usize,
    pub offset: u64,
    pub length: u64,
    pub label: Option<String>,
    pub scheme: String,
}

pub fn detect(img: &Image) -> Result<Vec<Volume>> {
    let mut mbr = [0u8; 512];
    let n = match img.read_at(0, &mut mbr) {
        Ok(n) => n,
        // Format yang tidak bisa dibaca native: biarkan Sleuth Kit yang menebak.
        Err(_) => return Ok(vec![whole(img)]),
    };
    if n < 512 || mbr[510] != 0x55 || mbr[511] != 0xaa {
        return Ok(vec![whole(img)]);
    }

    let mut has_gpt = false;
    for i in 0..4 {
        let e = &mbr[0x1be + i * 16..0x1be + i * 16 + 16];
        if e[4] == 0xee {
            has_gpt = true;
        }
    }
    if has_gpt {
        if let Ok(v) = read_gpt(img) {
            if !v.is_empty() {
                return Ok(v);
            }
        }
    }
    read_mbr(img, &mbr)
}

fn whole(img: &Image) -> Volume {
    Volume {
        index: 0,
        offset: 0,
        length: img.size,
        label: None,
        scheme: "whole".into(),
    }
}

fn read_mbr(img: &Image, mbr: &[u8; 512]) -> Result<Vec<Volume>> {
    let mut out = Vec::new();
    for i in 0..4 {
        let e = &mbr[0x1be + i * 16..0x1be + i * 16 + 16];
        let ptype = e[4];
        if ptype == 0 {
            continue;
        }
        let lba = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as u64;
        let sectors = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as u64;
        if lba == 0 || sectors == 0 {
            continue;
        }
        out.push(Volume {
            index: out.len(),
            offset: lba * 512,
            length: sectors * 512,
            label: None,
            scheme: format!("mbr/0x{ptype:02x}"),
        });
    }
    if out.is_empty() {
        Ok(vec![whole(img)])
    } else {
        Ok(out)
    }
}

fn read_gpt(img: &Image) -> Result<Vec<Volume>> {
    let mut hdr = [0u8; 92];
    img.read_at(512, &mut hdr)?;
    if &hdr[..8] != b"EFI PART" {
        return Ok(vec![]);
    }
    let entries_lba = u64::from_le_bytes(hdr[0x48..0x50].try_into().unwrap());
    let num = u32::from_le_bytes(hdr[0x50..0x54].try_into().unwrap()) as usize;
    let esz = u32::from_le_bytes(hdr[0x54..0x58].try_into().unwrap()) as usize;
    if esz < 128 || esz > 4096 || num == 0 || num > 4096 {
        return Ok(vec![]);
    }
    let mut buf = vec![0u8; esz * num];
    let got = img.read_at(entries_lba * 512, &mut buf)?;
    if got < esz {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    for i in 0..num {
        let start = i * esz;
        if start + esz > got {
            break;
        }
        let e = &buf[start..start + esz];
        if e[..16].iter().all(|&x| x == 0) {
            continue;
        }
        let first = u64::from_le_bytes(e[32..40].try_into().unwrap());
        let last = u64::from_le_bytes(e[40..48].try_into().unwrap());
        if last < first || first == 0 {
            continue;
        }
        let label: String = e[56..128]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .map(|c| char::from_u32(c as u32).unwrap_or('\u{fffd}'))
            .collect();
        out.push(Volume {
            index: out.len(),
            offset: first * 512,
            length: (last - first + 1) * 512,
            label: if label.trim().is_empty() {
                None
            } else {
                Some(label.trim().to_string())
            },
            scheme: "gpt".into(),
        });
    }
    Ok(out)
}
