//! Scanner keyword native: Aho-Corasick + pread paralel, tanpa proses eksternal.
//!
//! Ini jalur yang harus mengalahkan `grep -a` dan `strings | grep`.
//! Setiap thread membaca chunk sendiri lewat pread, jadi tidak ada kontensi.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use aho_corasick::AhoCorasick;
use anyhow::{bail, Context, Result};
use rayon::prelude::*;

use crate::view::View;

#[derive(Debug, Clone)]
pub struct ScanOpts {
    pub chunk: usize,
    pub threads: usize,
    pub max_hits: usize,
    pub context: usize,
}

impl Default for ScanOpts {
    fn default() -> Self {
        Self {
            chunk: 8 << 20,
            threads: 0, // 0 = auto
            max_hits: 200,
            context: 48,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub offset: u64,
    pub pattern: usize,
    pub context: String,
}

#[derive(Debug)]
pub struct ScanReport {
    pub bytes: u64,
    pub hits: Vec<Hit>,
    pub truncated: bool,
    pub elapsed_ms: u128,
}

impl ScanReport {
    pub fn mb_per_s(&self) -> f64 {
        let s = self.elapsed_ms as f64 / 1000.0;
        if s <= 0.0 {
            0.0
        } else {
            (self.bytes as f64 / (1024.0 * 1024.0)) / s
        }
    }
}

pub fn scan(path: &Path, patterns: &[Vec<u8>], opts: &ScanOpts) -> Result<ScanReport> {
    let t0 = Instant::now();
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let size = file.metadata()?.len();
    if size == 0 {
        return Ok(ScanReport {
            bytes: 0,
            hits: vec![],
            truncated: false,
            elapsed_ms: 0,
        });
    }

    let ac = Arc::new(AhoCorasick::builder().build(patterns)?);
    let overlap = patterns.iter().map(|p| p.len()).max().unwrap_or(1).saturating_sub(1);
    let chunk = opts.chunk.max(64 * 1024);
    let nchunks = size.div_ceil(chunk as u64) as usize;

    let threads = if opts.threads > 0 {
        opts.threads
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;

    let stop = AtomicBool::new(false);
    let per_chunk: Vec<Vec<Hit>> = pool.install(|| {
        (0..nchunks)
            .into_par_iter()
            .map(|i| {
                let start = i as u64 * chunk as u64;
                let len = (size - start).min(chunk as u64) as usize;
                if stop.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let want = len + overlap;
                let mut buf = vec![0u8; want];
                let mut got = 0usize;
                while got < want {
                    match file.read_at(&mut buf[got..], start + got as u64) {
                        Ok(0) => break,
                        Ok(n) => got += n,
                        Err(_) => break,
                    }
                }
                buf.truncate(got);
                let mut hits = Vec::new();
                for m in ac.find_iter(&buf) {
                    // Buang match yang seluruhnya di area overlap (milik chunk berikutnya).
                    if m.start() >= len {
                        break;
                    }
                    hits.push(Hit {
                        offset: start + m.start() as u64,
                        pattern: m.pattern().as_usize(),
                        context: context_of(&buf, m.start(), m.end(), opts.context),
                    });
                    if hits.len() >= opts.max_hits {
                        stop.store(true, Ordering::Relaxed);
                        break;
                    }
                }
                hits
            })
            .collect()
    });

    let mut hits: Vec<Hit> = per_chunk.into_iter().flatten().collect();
    hits.sort_by_key(|h| h.offset);
    let truncated = hits.len() > opts.max_hits;
    hits.truncate(opts.max_hits);

    Ok(ScanReport {
        bytes: size,
        hits,
        truncated,
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

/// Hasil scan byte mentah pada logical `View` (volume). `timed_out` true bila
/// batas waktu `deadline` tercapai sebelum seluruh volume selesai dipindai.
#[derive(Debug)]
pub struct ViewScanReport {
    pub bytes: u64,
    pub hits: Vec<Hit>,
    pub truncated: bool,
    pub timed_out: bool,
    pub elapsed_ms: u128,
}

/// Scan logical `View` per chunk dengan overlap (M12 `grep_raw`). Read-only,
/// sequential; berhenti saat `max_hits` atau `deadline` tercapai.
pub fn scan_view(
    view: &View<'_>,
    patterns: &[Vec<u8>],
    opts: &ScanOpts,
    deadline: Option<std::time::Instant>,
) -> Result<ViewScanReport> {
    let t0 = Instant::now();
    if patterns.is_empty() {
        bail!("no search patterns");
    }
    let ac = AhoCorasick::builder().build(patterns)?;
    let overlap = patterns.iter().map(|p| p.len()).max().unwrap_or(1).saturating_sub(1);
    let chunk = opts.chunk.max(64 * 1024);
    let size = view.size;
    let mut hits: Vec<Hit> = Vec::new();
    let mut truncated = false;
    let mut timed_out = false;
    let mut scanned = 0u64;
    let mut pos = 0u64;
    while pos < size {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                timed_out = true;
                break;
            }
        }
        if hits.len() >= opts.max_hits {
            truncated = true;
            break;
        }
        let len = (size - pos).min(chunk as u64) as usize;
        let want = len + overlap;
        let mut buf = vec![0u8; want];
        let mut got = 0usize;
        while got < want {
            match view.read_at(pos + got as u64, &mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) => {
                    if scanned == 0 {
                        return Err(e).context("volume read failed");
                    }
                    break;
                }
            }
        }
        if got == 0 {
            break;
        }
        buf.truncate(got);
        for m in ac.find_iter(&buf) {
            // Match yang seluruhnya di area overlap milik chunk berikutnya.
            if m.start() >= len {
                break;
            }
            if hits.len() >= opts.max_hits {
                truncated = true;
                break;
            }
            hits.push(Hit {
                offset: pos + m.start() as u64,
                pattern: m.pattern().as_usize(),
                context: context_of(&buf, m.start(), m.end(), opts.context),
            });
        }
        scanned += len as u64;
        pos += len as u64;
        if truncated || hits.len() >= opts.max_hits {
            if hits.len() >= opts.max_hits {
                truncated = true;
            }
            break;
        }
    }
    if let Some(dl) = deadline {
        if pos < size && Instant::now() >= dl {
            timed_out = true;
        }
    }
    Ok(ViewScanReport {
        bytes: scanned,
        hits,
        truncated,
        timed_out,
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

fn context_of(buf: &[u8], s: usize, e: usize, ctx: usize) -> String {
    let a = s.saturating_sub(ctx);
    let b = (e + ctx).min(buf.len());
    let mut out = String::with_capacity(b - a + 8);
    for &c in &buf[a..b] {
        match c {
            b'\n' | b'\r' | b'\t' => out.push(' '),
            0x20..=0x7e => out.push(c as char),
            _ => out.push('.'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn finds_pattern_across_chunk_boundary() {
        let dir = std::env::temp_dir().join(format!("forlite_scan_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("blob.bin");
        let mut f = File::create(&p).unwrap();
        let mut data = vec![b'a'; 100_000];
        data.extend_from_slice(b"flag{boundary}");
        data.extend(std::iter::repeat(b'z').take(100_000));
        f.write_all(&data).unwrap();
        drop(f);

        let opts = ScanOpts {
            chunk: 64 * 1024,
            threads: 2,
            max_hits: 10,
            context: 8,
        };
        let r = scan(&p, &[b"flag{".to_vec()], &opts).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].offset, 100_000);
        std::fs::remove_dir_all(&dir).ok();
    }
}
