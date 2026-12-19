//! Tampilan (view) pembacaan volume di atas `Image`.
//!
//! Volume biasa = jendela linear `[base, base+size)` di image.
//! Volume hasil pemetaan (mis. logical volume LVM) = daftar segmen byte yang
//! memetakan offset virtual volume ke offset fisik image. Volume LUKS =
//! jendela data payload yang didekripsi per sektor oleh `CryptCtx`.
//! Semua reader filesystem cukup memakai `View::read_at` sehingga tidak peduli
//! apakah datanya linear, di dalam VDI/VMDK, tersebar sebagai extent LVM,
//! atau terenkripsi LUKS.

use std::io;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::image::Image;
use crate::luks::CryptCtx;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    /// Offset virtual di dalam volume.
    pub voff: u64,
    /// Panjang segmen dalam byte.
    pub len: u64,
    /// Offset fisik di dalam image.
    pub poff: u64,
}

#[derive(Clone)]
pub struct View<'a> {
    pub img: &'a Image,
    pub base: u64,
    pub size: u64,
    pub segments: Option<Vec<Segment>>,
    /// Kalau ada, byte yang dibaca dari `img`/segmen adalah ciphertext LUKS
    /// dan didekripsi relatif terhadap awal view ini.
    pub crypt: Option<Arc<CryptCtx>>,
    /// Offset awal view ini di dalam koordinat `crypt` (kelipatan ukuran sektor).
    pub crypt_shift: u64,
}

impl<'a> View<'a> {
    pub fn plain(img: &'a Image, base: u64, size: u64) -> Self {
        Self {
            img,
            base,
            size,
            segments: None,
            crypt: None,
            crypt_shift: 0,
        }
    }

    pub fn mapped(img: &'a Image, size: u64, segments: Vec<Segment>) -> Self {
        Self {
            img,
            base: 0,
            size,
            segments: Some(segments),
            crypt: None,
            crypt_shift: 0,
        }
    }

    /// Pembacaan ciphertext/linear mentah (tanpa lapisan dekripsi).
    fn read_linear(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if off >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let total = (self.size - off).min(buf.len() as u64) as usize;
        let Some(segments) = &self.segments else {
            let mut got = 0usize;
            while got < total {
                let n = self
                    .img
                    .read_at(self.base + off + got as u64, &mut buf[got..total])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            return Ok(got);
        };
        let mut done = 0usize;
        while done < total {
            let pos = off + done as u64;
            let seg = segments
                .iter()
                .find(|s| pos >= s.voff && pos < s.voff + s.len);
            let Some(seg) = seg else {
                // Celah antar segmen (belum dialokasi): nol.
                buf[done..total].fill(0);
                return Ok(total);
            };
            let within = pos - seg.voff;
            let n = ((seg.len - within) as usize).min(total - done);
            let mut got = 0usize;
            while got < n {
                let r = self.img.read_at(
                    seg.poff + within + got as u64,
                    &mut buf[done + got..done + n],
                )?;
                if r == 0 {
                    break;
                }
                got += r;
            }
            if got < n {
                buf[done + got..done + n].fill(0);
            }
            done += n;
        }
        Ok(total)
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        if off >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let total = (self.size - off).min(buf.len() as u64) as usize;
        let Some(ctx) = &self.crypt else {
            return self.read_linear(off, buf);
        };
        let sec = ctx.sector_size() as u64;
        let map_err = |e: anyhow::Error| io::Error::new(io::ErrorKind::InvalidData, e.to_string());

        // Fast path: offset & panjang sejajar sektor (dipakai raw scan/FTS).
        let c_start = self.crypt_shift + off;
        if c_start % sec == 0 && total as u64 % sec == 0 {
            let mut got = 0usize;
            while got < total {
                let n = self.read_linear(off + got as u64, &mut buf[got..total])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            if got < total {
                buf[got..total].fill(0);
            }
            for (i, chunk) in buf[..total].chunks_exact_mut(sec as usize).enumerate() {
                ctx.decrypt_sector(c_start / sec + i as u64, chunk)
                    .map_err(map_err)?;
            }
            return Ok(total);
        }

        // Jalur umum: baca penuh tiap sektor yang terlibat lalu potong.
        let mut done = 0usize;
        let mut pos = off;
        let mut tmp = vec![0u8; sec as usize];
        while done < total {
            let c = self.crypt_shift + pos;
            let sec_idx = c / sec;
            let sec_off = (c % sec) as usize;
            let n = ((sec as usize) - sec_off).min(total - done);
            let sec_start = sec_idx * sec;
            let (read_off, skip) = if sec_start < self.crypt_shift {
                (0u64, (self.crypt_shift - sec_start) as usize)
            } else {
                (sec_start - self.crypt_shift, 0usize)
            };
            let mut secbuf = vec![0u8; sec as usize];
            let r = self.read_linear(read_off, &mut secbuf[skip..])?;
            let filled = (skip + r).min(sec as usize);
            if filled < sec as usize {
                secbuf[filled..].fill(0);
            }
            tmp.copy_from_slice(&secbuf);
            ctx.decrypt_sector(sec_idx, &mut tmp).map_err(map_err)?;
            buf[done..done + n].copy_from_slice(&tmp[sec_off..sec_off + n]);
            done += n;
            pos += n as u64;
        }
        Ok(total)
    }

    pub fn read_exact(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut got = 0usize;
        while got < buf.len() {
            let n = self.read_at(off + got as u64, &mut buf[got..])?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read melewati akhir volume",
                ));
            }
            got += n;
        }
        Ok(())
    }

    /// Sub-window `[off, off+len)` dari view ini (segmen ikut digeser).
    pub fn shifted(&self, off: u64, len: u64) -> View<'a> {
        let avail = self.size.saturating_sub(off);
        let len = len.min(avail);
        if let Some(segs) = &self.segments {
            let end = off.saturating_add(len);
            let mut out = Vec::new();
            for s in segs {
                let s_end = s.voff.saturating_add(s.len);
                let a = s.voff.max(off);
                let b = s_end.min(end);
                if a < b {
                    out.push(Segment {
                        voff: a - off,
                        len: b - a,
                        poff: s.poff + (a - s.voff),
                    });
                }
            }
            View {
                img: self.img,
                base: 0,
                size: len,
                segments: Some(out),
                crypt: self.crypt.clone(),
                crypt_shift: self.crypt_shift + off,
            }
        } else {
            View {
                img: self.img,
                base: self.base + off,
                size: len,
                segments: None,
                crypt: self.crypt.clone(),
                crypt_shift: self.crypt_shift + off,
            }
        }
    }

    /// Pasang lapisan dekripsi pada view ini (posisi byte tetap sama).
    pub fn with_crypt(mut self, ctx: Arc<CryptCtx>) -> Self {
        self.crypt = Some(ctx);
        self.crypt_shift = 0;
        self
    }
}

/// View dari `VolumeRec` (offset linear atau peta segmen LVM).
pub fn view_for_volume<'a>(
    img: &'a Image,
    offset: u64,
    length: u64,
    segments: Option<Vec<Segment>>,
) -> View<'a> {
    match segments {
        Some(s) if !s.is_empty() => View::mapped(img, length, s),
        _ => View::plain(img, offset, length),
    }
}
