//! Probe filesystem pada offset tertentu: kenali jenisnya, label, dan UUID.

use anyhow::Result;

use crate::image::Image;
use crate::view::View;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsKind {
    Ext,
    Ntfs,
    Fat,
    Exfat,
    Xfs,
    Btrfs,
    Squashfs,
    Cpio,
    Luks,
    Lvm2,
    Unknown,
}

impl FsKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FsKind::Ext => "ext",
            FsKind::Ntfs => "ntfs",
            FsKind::Fat => "fat",
            FsKind::Exfat => "exfat",
            FsKind::Xfs => "xfs",
            FsKind::Btrfs => "btrfs",
            FsKind::Squashfs => "squashfs",
            FsKind::Cpio => "cpio",
            FsKind::Luks => "luks",
            FsKind::Lvm2 => "lvm2",
            FsKind::Unknown => "unknown",
        }
    }

    /// Filesystem yang bisa di-index Sleuth Kit langsung.
    pub fn tsk_indexable(self) -> bool {
        matches!(self, FsKind::Ext | FsKind::Ntfs | FsKind::Fat)
    }
}

#[derive(Debug, Clone)]
pub struct FsInfo {
    pub kind: FsKind,
    pub label: Option<String>,
    pub uuid: Option<String>,
}

impl FsInfo {
    fn bare(kind: FsKind) -> Self {
        Self {
            kind,
            label: None,
            uuid: None,
        }
    }
}

pub fn probe(img: &Image, offset: u64) -> Result<FsInfo> {
    let view = View::plain(img, 0, img.size);
    probe_view(&view, offset)
}

pub fn probe_view(view: &View<'_>, offset: u64) -> Result<FsInfo> {
    let mut sb = [0u8; 0x10048];
    let n = view.read_at(offset, &mut sb).unwrap_or(0);
    let b = &sb[..n];
    if b.starts_with(b"hsqs") {
        return Ok(FsInfo::bare(FsKind::Squashfs));
    }
    if b.starts_with(b"LUKS\xba\xbe") {
        return Ok(FsInfo::bare(FsKind::Luks));
    }
    let mut lvm_off = 0usize;
    while lvm_off + 8 <= b.len().min(4096) && lvm_off < 2048 {
        if &b[lvm_off..lvm_off + 8] == b"LABELONE" {
            return Ok(FsInfo::bare(FsKind::Lvm2));
        }
        lvm_off += 512;
    }
    if b.starts_with(b"XFSB") {
        let label = b
            .get(0x6c..0x78)
            .map(|s| trim_nul(s))
            .filter(|s| !s.is_empty());
        let uuid = b.get(0x20..0x30).map(hex_uuid);
        return Ok(FsInfo {
            kind: FsKind::Xfs,
            label,
            uuid,
        });
    }
    if b.len() >= 11 && b[3..].starts_with(b"NTFS    ") {
        let label = crate::ntfs::Ntfs::open(view.clone())
            .ok()
            .and_then(|fs| fs.label().map(str::to_string));
        return Ok(FsInfo {
            kind: FsKind::Ntfs,
            label,
            uuid: None,
        });
    }
    if b.len() >= 11 && b[3..].starts_with(b"EXFAT   ") {
        let label = crate::exfat::Exfat::open(view.clone())
            .ok()
            .and_then(|fs| fs.label().map(str::to_string));
        return Ok(FsInfo {
            kind: FsKind::Exfat,
            label,
            uuid: None,
        });
    }
    if b.len() >= 0x10048 && b[0x10040..].starts_with(b"_BHRfS_M") {
        return Ok(FsInfo::bare(FsKind::Btrfs));
    }
    if b.len() >= 62 && b[54..].starts_with(b"FAT") {
        return Ok(FsInfo {
            kind: FsKind::Fat,
            label: crate::fat::probe_label(b),
            uuid: None,
        });
    }
    if b.len() >= 86 && b[82..].starts_with(b"FAT32") {
        return Ok(FsInfo {
            kind: FsKind::Fat,
            label: crate::fat::probe_label(b),
            uuid: None,
        });
    }

    // ext2/3/4: superblock di +1024, magic 0xEF53 di +0x38.
    if b.len() >= 1024 + 0x78 + 16 {
        let magic = u16::from_le_bytes([b[1080], b[1081]]);
        if magic == 0xEF53 {
            let label = trim_nul(&b[1144..1160]);
            let uuid = Some(hex_uuid(&b[1128..1144]));
            return Ok(FsInfo {
                kind: FsKind::Ext,
                label: if label.is_empty() { None } else { Some(label) },
                uuid,
            });
        }
    }

    // cpio / initramfs terkompresi: cek magic setelah dekompresi prefix.
    if crate::cpio::looks_like(view) {
        return Ok(FsInfo::bare(FsKind::Cpio));
    }

    Ok(FsInfo::bare(FsKind::Unknown))
}

fn trim_nul(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

fn hex_uuid(b: &[u8]) -> String {
    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    if h.len() == 16 {
        format!(
            "{}-{}-{}-{}-{}",
            h[0..4].join(""),
            h[4..6].join(""),
            h[6..8].join(""),
            h[8..10].join(""),
            h[10..16].join("")
        )
    } else {
        h.join("")
    }
}
