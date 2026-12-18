//! Tampilan (view) pembacaan volume di atas `Image`.
//!
//! Volume biasa = jendela linear `[base, base+size)` di image.
//! Volume hasil pemetaan (mis. logical volume LVM) = daftar segmen byte yang
//! memetakan offset virtual volume ke offset fisik image. Semua reader
//! filesystem cukup memakai `View::read_at` sehingga tidak peduli apakah
//! datanya linear, di dalam VDI/VMDK, atau tersebar sebagai extent LVM.

use std::io;

use serde::{Deserialize, Serialize};

use crate::image::Image;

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
}

impl<'a> View<'a> {
    pub fn plain(img: &'a Image, base: u64, size: u64) -> Self {
        Self {
            img,
            base,
            size,
            segments: None,
        }
    }

    pub fn mapped(img: &'a Image, size: u64, segments: Vec<Segment>) -> Self {
        Self {
            img,
            base: 0,
            size,
            segments: Some(segments),
        }
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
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
                let r = self
                    .img
                    .read_at(seg.poff + within + got as u64, &mut buf[done + got..done + n])?;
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
