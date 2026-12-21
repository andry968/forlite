//! Reader ext4/ext3/ext2 native: superblock, group descriptor, inode, extent
//! tree + indirect block, direktori linear/htree (daun tetap linear), dan
//! pemulihan nama file terhapus dari slack dirent.
//!
//! Semua pembacaan lewat `View`, jadi bekerja langsung di atas raw, VDI,
//! VMDK, maupun logical volume LVM tanpa cache dan tanpa `icat`/`fls`.

use std::collections::{HashSet, VecDeque};

use anyhow::{bail, Context, Result};

use crate::db::{KIND_DIR, KIND_FILE, KIND_LINK, KIND_OTHER};
use crate::view::View;

const EXT4_EXTENTS_FL: u32 = 0x0008_0000;
const INCOMPAT_FILETYPE: u32 = 0x0002;
const INCOMPAT_64BIT: u32 = 0x0080;
const EXTENT_MAGIC: u16 = 0xF30A;

#[derive(Debug, Clone)]
pub struct Inode {
    pub ino: u32,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub crtime: i64,
    pub dtime: u32,
    pub links: u16,
    pub flags: u32,
    pub blocks: u64,
    pub raw_block: [u8; 60],
}

impl Inode {
    pub fn kind(&self) -> u8 {
        match self.mode & 0xF000 {
            0x4000 => KIND_DIR,
            0x8000 => KIND_FILE,
            0xA000 => KIND_LINK,
            _ => KIND_OTHER,
        }
    }

    pub fn perms(&self) -> u32 {
        (self.mode & 0x0FFF) as u32
    }
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub inode: u32,
    pub name: String,
    pub file_type: u8,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct WalkEntry {
    pub inode: u32,
    pub parent_path: String,
    pub path: String,
    pub name: String,
    pub kind: u8,
    pub size: i64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub crtime: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Group {
    inode_table: u64,
    inode_bitmap: u64,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    lblk: u64,
    pblk: u64,
    len: u32,
    unwritten: bool,
}

pub struct Ext4<'a> {
    view: View<'a>,
    pub block_size: u64,
    pub inodes_count: u32,
    pub blocks_count: u64,
    pub inodes_per_group: u32,
    pub blocks_per_group: u32,
    pub inode_size: u16,
    pub desc_size: u16,
    pub feature_incompat: u32,
    first_data_block: u32,
    filetype: bool,
    groups: Vec<Group>,
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn round4(n: usize) -> usize {
    (n + 3) & !3
}

impl<'a> Ext4<'a> {
    pub fn open(view: View<'a>) -> Result<Self> {
        if view.size < 2048 {
            bail!("ext: volume is too small");
        }
        let mut sb = [0u8; 1024];
        view.read_exact(1024, &mut sb)
            .context("ext: failed to read superblock")?;
        if le16(&sb, 56) != 0xEF53 {
            bail!("ext: superblock magic is not 0xEF53");
        }
        let log_bs = le32(&sb, 24);
        if log_bs > 6 {
            bail!("ext: invalid log_block_size {log_bs}");
        }
        let block_size = 1024u64 << log_bs;
        let incompat = le32(&sb, 96);
        let blocks_lo = le32(&sb, 4) as u64;
        let blocks_hi = if incompat & INCOMPAT_64BIT != 0 {
            le32(&sb, 0x150) as u64
        } else {
            0
        };
        let blocks_count = blocks_lo | (blocks_hi << 32);
        let inodes_count = le32(&sb, 0);
        let first_data_block = le32(&sb, 20);
        let blocks_per_group = le32(&sb, 32);
        let inodes_per_group = le32(&sb, 40);
        if blocks_per_group == 0 || inodes_per_group == 0 || inodes_count == 0 {
            bail!("ext: invalid superblock geometry");
        }
        let rev = le32(&sb, 76);
        let mut inode_size = if rev == 0 { 128 } else { le16(&sb, 88) } as u64;
        if inode_size < 128 {
            inode_size = 128;
        }
        if inode_size > block_size {
            bail!("ext: inode_size {inode_size} > block_size");
        }
        let desc_size = if incompat & INCOMPAT_64BIT != 0 {
            le16(&sb, 0xFE).max(32)
        } else {
            32
        };
        if desc_size < 32 || desc_size as u64 > block_size {
            bail!("ext: invalid desc_size {desc_size}");
        }

        let group_count = (blocks_count.saturating_sub(first_data_block as u64))
            .div_ceil(blocks_per_group as u64) as usize;
        if group_count == 0 || group_count > 1_000_000 {
            bail!("ext: unreasonable group count {group_count}");
        }
        let gdt_off = (first_data_block as u64 + 1) * block_size;
        let gdt_len = group_count * desc_size as usize;
        if gdt_len > 64 << 20 {
            bail!("ext: group descriptor table is too large");
        }
        let mut gdt = vec![0u8; gdt_len];
        view.read_exact(gdt_off, &mut gdt)
            .context("ext: failed to read group descriptor table")?;
        let mut groups = Vec::with_capacity(group_count);
        for g in 0..group_count {
            let d = &gdt[g * desc_size as usize..(g + 1) * desc_size as usize];
            let mut inode_bitmap = le32(d, 4) as u64;
            let mut inode_table = le32(d, 8) as u64;
            if desc_size >= 64 {
                inode_bitmap |= (le32(d, 36) as u64) << 32;
                inode_table |= (le32(d, 40) as u64) << 32;
            }
            groups.push(Group {
                inode_table,
                inode_bitmap,
            });
        }

        Ok(Self {
            view,
            block_size,
            inodes_count,
            blocks_count,
            inodes_per_group,
            blocks_per_group,
            inode_size: inode_size as u16,
            desc_size,
            feature_incompat: incompat,
            first_data_block,
            filetype: incompat & INCOMPAT_FILETYPE != 0,
            groups,
        })
    }

    fn block_off(&self, blk: u64) -> u64 {
        blk * self.block_size
    }

    fn read_block(&self, blk: u64) -> Result<Vec<u8>> {
        if blk >= self.blocks_count {
            bail!("ext: block {blk} is outside the filesystem");
        }
        let mut b = vec![0u8; self.block_size as usize];
        self.view
            .read_exact(self.block_off(blk), &mut b)
            .with_context(|| format!("ext: failed to read block {blk}"))?;
        Ok(b)
    }

    fn read_u32_at(&self, blk: u64, idx: usize) -> Result<u32> {
        if blk == 0 {
            return Ok(0);
        }
        let mut b = [0u8; 4];
        self.view
            .read_exact(self.block_off(blk) + idx as u64 * 4, &mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn read_inode(&self, ino: u32) -> Result<Inode> {
        if ino == 0 || ino > self.inodes_count {
            bail!("ext: inode {ino} is out of range (1..{})", self.inodes_count);
        }
        let group = ((ino - 1) / self.inodes_per_group) as usize;
        let idx = ((ino - 1) % self.inodes_per_group) as u64;
        let grp = *self
            .groups
            .get(group)
            .with_context(|| format!("ext: group {group} does not exist"))?;
        let off = self.block_off(grp.inode_table) + idx * self.inode_size as u64;
        let want = (self.inode_size as usize).min(512);
        let mut b = [0u8; 512];
        self.view
            .read_exact(off, &mut b[..want])
            .with_context(|| format!("ext: failed to read inode {ino}"))?;
        let b = &b[..want];
        let mode = le16(b, 0);
        let mut uid = le16(b, 2) as u32;
        let mut gid = le16(b, 0x18) as u32;
        if want >= 0x7C {
            uid |= (le16(b, 0x78) as u32) << 16;
            gid |= (le16(b, 0x7A) as u32) << 16;
        }
        let size_lo = le32(b, 4) as u64;
        let is_reg = mode & 0xF000 == 0x8000;
        let is_dir = mode & 0xF000 == 0x4000;
        let size = if is_reg && want >= 0x70 {
            size_lo | ((le32(b, 0x6C) as u64) << 32)
        } else if is_dir && self.feature_incompat & 0x0040 != 0 && want >= 0x70 {
            // ext4 large_dir: i_size_high valid untuk direktori juga.
            size_lo
        } else {
            size_lo
        };
        let dtime = le32(b, 0x14);
        let mut blocks = le32(b, 0x1C) as u64;
        if want >= 0x76 {
            blocks |= (le16(b, 0x74) as u64) << 32;
        }
        let flags = le32(b, 0x20);
        let mut raw_block = [0u8; 60];
        raw_block.copy_from_slice(&b[0x28..0x64]);
        let mut crtime = 0i64;
        if want >= 0x94 {
            let extra = le16(b, 0x80) as usize;
            if extra >= 0x14 {
                crtime = le32(b, 0x90) as i64;
            }
        }
        Ok(Inode {
            ino,
            mode,
            uid,
            gid,
            size,
            atime: le32(b, 8) as i64,
            ctime: le32(b, 12) as i64,
            mtime: le32(b, 16) as i64,
            crtime,
            dtime,
            links: le16(b, 0x1A),
            flags,
            blocks,
            raw_block,
        })
    }

    pub fn is_inode_allocated(&self, ino: u32) -> bool {
        if ino == 0 || ino > self.inodes_count {
            return false;
        }
        let group = ((ino - 1) / self.inodes_per_group) as usize;
        let idx = ((ino - 1) % self.inodes_per_group) as u64;
        let Some(grp) = self.groups.get(group) else {
            return false;
        };
        if grp.inode_bitmap == 0 {
            return false;
        }
        let mut byte = [0u8; 1];
        let off = self.block_off(grp.inode_bitmap) + idx / 8;
        if self.view.read_exact(off, &mut byte).is_err() {
            return false;
        }
        byte[0] & (1 << (idx % 8)) != 0
    }

    fn has_extents(&self, inode: &Inode) -> bool {
        inode.flags & EXT4_EXTENTS_FL != 0
            || (inode.kind() != KIND_OTHER && le16(&inode.raw_block, 0) == EXTENT_MAGIC)
    }

    fn parse_extent_node(
        &self,
        node: &[u8],
        guard: u32,
        out: &mut Vec<Run>,
    ) -> Result<()> {
        if guard == 0 || node.len() < 12 {
            bail!("ext: extent tree is too deep / corrupt");
        }
        if le16(node, 0) != EXTENT_MAGIC {
            bail!("ext: bad extent magic");
        }
        let entries = le16(node, 2) as usize;
        let max = le16(node, 4) as usize;
        let depth = le16(node, 6);
        if entries > max || 12 + entries * 12 > node.len() {
            bail!("ext: invalid extent entry count");
        }
        if depth == 0 {
            for i in 0..entries {
                let e = &node[12 + i * 12..12 + (i + 1) * 12];
                let lblk = le32(e, 0) as u64;
                let elen = le16(e, 4);
                if elen == 0 {
                    continue;
                }
                let (len, unwritten) = if elen > 32768 {
                    (elen - 32768, true)
                } else {
                    (elen, false)
                };
                let hi = le16(e, 6) as u64;
                let lo = le32(e, 8) as u64;
                out.push(Run {
                    lblk,
                    pblk: lo | (hi << 32),
                    len: len as u32,
                    unwritten,
                });
            }
        } else {
            for i in 0..entries {
                let e = &node[12 + i * 12..12 + (i + 1) * 12];
                let leaf_lo = le32(e, 4) as u64;
                let leaf_hi = le16(e, 8) as u64;
                let blk = leaf_lo | (leaf_hi << 32);
                let child = self.read_block(blk)?;
                self.parse_extent_node(&child, guard - 1, out)?;
            }
        }
        Ok(())
    }

    fn extent_runs(&self, inode: &Inode) -> Result<Vec<Run>> {
        let mut out = Vec::new();
        // Header root ada di 60 byte i_block; kalau entri tidak muat (mis.
        // extent tree dalam), parse tetap membaca child dari disk.
        self.parse_extent_node(&inode.raw_block, 8, &mut out)?;
        out.sort_by_key(|r| r.lblk);
        Ok(out)
    }

    fn indirect_root(&self, inode: &Inode, idx: usize) -> u32 {
        le32(&inode.raw_block, idx * 4)
    }

    fn map_indirect(&self, inode: &Inode, lblk: u64) -> Result<Option<u64>> {
        let per = (self.block_size / 4) as u64;
        if lblk < 12 {
            let b = self.indirect_root(inode, lblk as usize);
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        let mut idx = lblk - 12;
        if idx < per {
            let root = self.indirect_root(inode, 12);
            if root == 0 {
                return Ok(None);
            }
            let b = self.read_u32_at(root as u64, idx as usize)?;
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        idx -= per;
        if idx < per * per {
            let root = self.indirect_root(inode, 13);
            if root == 0 {
                return Ok(None);
            }
            let l1 = self.read_u32_at(root as u64, (idx / per) as usize)?;
            if l1 == 0 {
                return Ok(None);
            }
            let b = self.read_u32_at(l1 as u64, (idx % per) as usize)?;
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        idx -= per * per;
        if idx < per * per * per {
            let root = self.indirect_root(inode, 14);
            if root == 0 {
                return Ok(None);
            }
            let l1 = self.read_u32_at(root as u64, (idx / (per * per)) as usize)?;
            if l1 == 0 {
                return Ok(None);
            }
            let l2 = self.read_u32_at(l1 as u64, ((idx / per) % per) as usize)?;
            if l2 == 0 {
                return Ok(None);
            }
            let b = self.read_u32_at(l2 as u64, (idx % per) as usize)?;
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        bail!("ext: logical block {lblk} is outside indirect range (file too large)");
    }

    /// Baca maksimal `max` byte pertama dari inode (file, symlink, dll).
    pub fn read_head(&self, inode: &Inode, max: usize) -> Result<Vec<u8>> {
        if max == 0 || inode.size == 0 {
            return Ok(Vec::new());
        }
        let total = (inode.size.min(max as u64)) as usize;
        // Fast symlink: target inline di i_block.
        if inode.kind() == KIND_LINK && inode.size <= 60 && inode.blocks == 0 {
            return Ok(inode.raw_block[..total].to_vec());
        }
        let mut out = vec![0u8; total];
        let bs = self.block_size as usize;
        if self.has_extents(inode) {
            let runs = self.extent_runs(inode)?;
            for r in runs {
                if r.unwritten {
                    continue;
                }
                let run_start = r.lblk * self.block_size;
                let run_end = run_start + r.len as u64 * self.block_size;
                if run_start >= total as u64 {
                    break;
                }
                let end = run_end.min(total as u64);
                let mut pos = run_start;
                while pos < end {
                    let within = (pos - run_start) % self.block_size;
                    let chunk = ((self.block_size - within) as usize).min((end - pos) as usize);
                    let pblk = r.pblk + (pos - run_start) / self.block_size;
                    let dst = pos as usize;
                    self.view
                        .read_exact(self.block_off(pblk) + within, &mut out[dst..dst + chunk])
                        .with_context(|| {
                            format!("ext: failed to read data of inode {} block {pblk}", inode.ino)
                        })?;
                    pos += chunk as u64;
                }
            }
        } else {
            let mut pos = 0usize;
            while pos < total {
                let lblk = (pos / bs) as u64;
                let within = pos % bs;
                let chunk = (bs - within).min(total - pos);
                if let Some(pblk) = self.map_indirect(inode, lblk)? {
                    self.view
                        .read_exact(self.block_off(pblk) + within as u64, &mut out[pos..pos + chunk])
                        .with_context(|| {
                            format!("ext: failed to read data of inode {} block {pblk}", inode.ino)
                        })?;
                }
                pos += chunk;
            }
        }
        Ok(out)
    }

    pub fn read_file_by_ino(&self, ino: u32, max: usize) -> Result<Vec<u8>> {
        let inode = self.read_inode(ino)?;
        self.read_head(&inode, max)
    }

    /// Daftar entri direktori, termasuk nama terhapus yang tersisa di slack
    /// dirent (slot yang sudah digabung ke entri sebelumnya).
    pub fn read_dir(&self, dir_ino: u32) -> Result<Vec<DirEntry>> {
        let inode = self.read_inode(dir_ino)?;
        if inode.kind() != KIND_DIR {
            bail!("ext: inode {dir_ino} is not a directory");
        }
        if inode.size > 512 << 20 {
            bail!("ext: directory inode {dir_ino} is too large ({} bytes)", inode.size);
        }
        let data = self.read_head(&inode, inode.size as usize)?;
        let bs = self.block_size as usize;
        let mut out = Vec::new();
        let mut seen: HashSet<(u32, String)> = HashSet::new();
        let mut missing = 0u32;

        for block in data.chunks(bs) {
            if block.is_empty() {
                continue;
            }
            let mut pos = 0usize;
            while pos + 8 <= block.len() {
                let ino = le32(block, pos);
                let rec_len = le16(block, pos + 4) as usize;
                let (name_len, ft) = if self.filetype {
                    (block[pos + 6] as usize, block[pos + 7])
                } else {
                    (le16(block, pos + 6) as usize, 0u8)
                };
                if rec_len < 8 || rec_len % 4 != 0 || pos + rec_len > block.len() {
                    break;
                }
                let min_len = round4(8 + name_len);
                if ino != 0 && name_len > 0 && min_len <= rec_len && pos + 8 + name_len <= block.len() {
                    let name = String::from_utf8_lossy(&block[pos + 8..pos + 8 + name_len]).to_string();
                    if name != "." && name != ".." && !name.is_empty() {
                        let deleted = !self.is_inode_allocated(ino);
                        if seen.insert((ino, name.clone())) {
                            out.push(DirEntry {
                                inode: ino,
                                name,
                                file_type: ft,
                                deleted,
                            });
                        }
                    }
                } else {
                    missing += 1;
                }
                // Slack: sisa slot lama di dalam rec_len entri ini.
                if rec_len > min_len {
                    let end = pos + rec_len;
                    let mut sp = pos + min_len;
                    while sp + 8 <= end {
                        let cino = le32(block, sp);
                        let crec = le16(block, sp + 4) as usize;
                        let (clen, cft) = if self.filetype {
                            (block[sp + 6] as usize, block[sp + 7])
                        } else {
                            (le16(block, sp + 6) as usize, 0u8)
                        };
                        let cmin = round4(8 + clen);
                        let ok = cino >= 1
                            && cino <= self.inodes_count
                            && clen >= 1
                            && clen <= 255
                            && crec >= cmin
                            && crec % 4 == 0
                            && sp + crec <= end
                            && sp + 8 + clen <= end
                            && {
                                let nb = &block[sp + 8..sp + 8 + clen];
                                nb.iter().all(|&c| c >= 0x20 && c != b'/' && c != 0x7f)
                                    && !(clen == 1 && nb[0] == b'.')
                                    && !(clen == 2 && nb == b"..")
                            };
                        if ok {
                            let name =
                                String::from_utf8_lossy(&block[sp + 8..sp + 8 + clen]).to_string();
                            if seen.insert((cino, name.clone())) {
                                out.push(DirEntry {
                                    inode: cino,
                                    name,
                                    file_type: cft,
                                    deleted: true,
                                });
                            }
                            sp += crec;
                        } else {
                            sp += 4;
                        }
                    }
                }
                pos += rec_len;
            }
        }
        let _ = missing;
        Ok(out)
    }

    /// Telusuri seluruh pohon direktori dari inode root (2), streaming per entri.
    pub fn walk_each<F: FnMut(WalkEntry)>(&self, mut f: F) -> Result<()> {
        let root = self.read_inode(2).context("ext: failed to read root inode")?;
        if root.kind() != KIND_DIR {
            bail!("ext: inode 2 is not a directory");
        }
        f(WalkEntry {
            inode: 2,
            parent_path: String::new(),
            path: "/".into(),
            name: "/".into(),
            kind: KIND_DIR,
            size: root.size as i64,
            mode: root.perms(),
            uid: root.uid,
            gid: root.gid,
            atime: root.atime,
            mtime: root.mtime,
            ctime: root.ctime,
            crtime: root.crtime,
            deleted: false,
        });
        let mut queue: VecDeque<(u32, String)> = VecDeque::new();
        queue.push_back((2, "/".to_string()));
        let mut visited_dirs: HashSet<u32> = HashSet::new();
        visited_dirs.insert(2);

        while let Some((dir_ino, dir_path)) = queue.pop_front() {
            let entries = match self.read_dir(dir_ino) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for e in entries {
                let inode = match self.read_inode(e.inode) {
                    Ok(i) => i,
                    Err(_) => continue,
                };
                let path = if dir_path == "/" {
                    format!("/{}", e.name)
                } else {
                    format!("{}/{}", dir_path, e.name)
                };
                let kind = inode.kind();
                f(WalkEntry {
                    inode: e.inode,
                    parent_path: dir_path.clone(),
                    path: path.clone(),
                    name: e.name.clone(),
                    kind,
                    size: inode.size as i64,
                    mode: inode.perms(),
                    uid: inode.uid,
                    gid: inode.gid,
                    atime: inode.atime,
                    mtime: inode.mtime,
                    ctime: inode.ctime,
                    crtime: inode.crtime,
                    deleted: e.deleted,
                });
                if kind == KIND_DIR && !e.deleted && visited_dirs.insert(e.inode) {
                    queue.push_back((e.inode, path));
                }
            }
        }
        let _ = self.first_data_block;
        let _ = self.desc_size;
        Ok(())
    }

    pub fn walk(&self) -> Result<Vec<WalkEntry>> {
        let mut out = Vec::new();
        self.walk_each(|e| out.push(e))?;
        Ok(out)
    }
}
