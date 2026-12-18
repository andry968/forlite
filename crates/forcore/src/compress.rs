//! Dekompresi bersama untuk squashfs (blok) dan initramfs/cpio (stream).

use std::io::Read;

use anyhow::{bail, Context, Result};

pub fn gzip_stream(data: &[u8]) -> Result<Vec<u8>> {
    let mut d = flate2::read::GzDecoder::new(data);
    let mut out = Vec::new();
    d.read_to_end(&mut out).context("gzip decode gagal")?;
    Ok(out)
}

pub fn zlib_block(data: &[u8], hint: usize) -> Result<Vec<u8>> {
    let mut d = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::with_capacity(hint);
    d.read_to_end(&mut out).context("zlib decode gagal")?;
    Ok(out)
}

pub fn xz_block(data: &[u8]) -> Result<Vec<u8>> {
    let mut cur = std::io::Cursor::new(data);
    let mut out = Vec::new();
    lzma_rs::xz_decompress(&mut cur, &mut out).context("xz decode gagal")?;
    Ok(out)
}

pub fn zstd_block(data: &[u8]) -> Result<Vec<u8>> {
    let out = zstd::stream::decode_all(data).context("zstd decode gagal")?;
    Ok(out)
}

pub fn lz4_block(data: &[u8], out_size: usize) -> Result<Vec<u8>> {
    let mut out = vec![0u8; out_size];
    let n = lz4_flex::block::decompress_into(data, &mut out).context("lz4 decode gagal")?;
    out.truncate(n);
    Ok(out)
}

/// Dekompresi stream initramfs (gzip / xz / zstd) penuh, dengan batas ukuran.
pub fn stream_auto(data: &[u8], max_out: usize) -> Result<Option<Vec<u8>>> {
    if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
        let mut d = flate2::read::GzDecoder::new(data);
        return Ok(Some(read_limited(&mut d, max_out)?));
    }
    if data.len() >= 6 && &data[..6] == b"\xfd7zXZ\x00" {
        let mut cur = std::io::Cursor::new(data);
        let mut out = Vec::new();
        lzma_rs::xz_decompress(&mut cur, &mut out).context("xz decode gagal")?;
        if out.len() > max_out {
            bail!("hasil dekompresi xz melebihi batas");
        }
        return Ok(Some(out));
    }
    if data.len() >= 4 && data[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        let mut d = zstd::stream::Decoder::new(data).context("zstd decoder gagal")?;
        return Ok(Some(read_limited(&mut d, max_out)?));
    }
    Ok(None)
}

/// Dekompresi beberapa byte pertama dari stream terkompresi untuk
/// mendeteksi magic di dalamnya (mis. initramfs gzip berisi cpio).
pub fn decompress_prefix(data: &[u8], want: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; want];
    if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
        let mut d = flate2::read::GzDecoder::new(data);
        let mut got = 0;
        while got < want {
            match d.read(&mut out[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        out.truncate(got);
        return if got == want { Some(out) } else { None };
    }
    if data.len() >= 6 && &data[..6] == b"\xfd7zXZ\x00" {
        let mut cur = std::io::Cursor::new(data);
        let mut full = Vec::new();
        if lzma_rs::xz_decompress(&mut cur, &mut full).is_ok() && full.len() >= want {
            full.truncate(want);
            return Some(full);
        }
        return None;
    }
    if data.len() >= 4 && data[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        let mut d = zstd::stream::Decoder::new(data).ok()?;
        let mut got = 0;
        while got < want {
            match d.read(&mut out[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        if got == want {
            return Some(out);
        }
    }
    None
}

fn read_limited(r: &mut impl Read, max_out: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf).context("dekompresi stream gagal")?;
        if n == 0 {
            break;
        }
        if out.len() + n > max_out {
            bail!("hasil dekompresi melebihi batas {} byte", max_out);
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}
