//! Materialisasi raw sparse untuk format yang belum bisa dibaca Sleuth Kit
//! secara langsung (VDI, VMDK descriptor).
//!
//! Hanya blok yang tidak nol yang ditulis ke disk, jadi ongkosnya kira-kira
//! sebesar data teralokasi di image, bukan ukuran virtual disk.
//! Catatan: ini jembatan M1. Setelah reader ext4 native ada (M2), cache ini
//! tidak diperlukan lagi untuk indexing.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::Result;

use crate::image::Image;

const CHUNK: usize = 4 << 20;

pub fn materialize_raw(img: &Image, out: &Path) -> Result<()> {
    let mut f = File::create(out)?;
    let mut buf = vec![0u8; CHUNK];
    let mut pos = 0u64;
    while pos < img.size {
        let n = ((img.size - pos) as usize).min(CHUNK);
        let got = img.read_at(pos, &mut buf[..n])?;
        if got == 0 {
            break;
        }
        if buf[..got].iter().any(|&b| b != 0) {
            f.seek(SeekFrom::Start(pos))?;
            f.write_all(&buf[..got])?;
        }
        pos += got as u64;
    }
    f.set_len(img.size)?;
    f.sync_all()?;
    Ok(())
}
