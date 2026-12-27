//! Cross-platform positional file reads (Unix `pread` / Windows `seek_read`).

use std::fs::File;
use std::io;

#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;

/// Read bytes at `offset` without changing the shared file cursor.
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    #[cfg(unix)]
    {
        FileExt::read_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        FileExt::seek_read(file, buf, offset)
    }
}

/// Fill `buf` from `offset`, retrying short reads and EINTR.
pub fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match read_at(file, buf, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "failed to fill whole buffer",
                ))
            }
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn read_at_large_offset_and_exact_retry() {
        let path = std::env::temp_dir().join(format!("forlite_io_test_{}.bin", std::process::id()));
        let mut f = File::create(&path).unwrap();
        let off: u64 = 1024 * 1024 + 17;
        f.write_all(&vec![0u8; off as usize]).unwrap();
        f.write_all(b"needle").unwrap();
        f.sync_all().unwrap();
        drop(f);
        let f = File::open(&path).unwrap();
        let mut b = [0u8; 6];
        assert_eq!(read_at(&f, &mut b, off).unwrap(), 6);
        assert_eq!(&b, b"needle");
        let mut b2 = [0u8; 6];
        read_exact_at(&f, &mut b2, off).unwrap();
        assert_eq!(&b2, b"needle");
        let _ = std::fs::remove_file(&path);
    }
}
