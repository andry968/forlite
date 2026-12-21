//! Reader SquashFS 4.0 native (little-endian): superblock, metadata block
//! terkompresi (gzip/zlib, xz, lz4, zstd), inode basic + extended, direktori,
//! fragmen, dan tabel id. Dipakai untuk rootfs / snap / AppImage / initramfs.

use std::collections::{HashSet, VecDeque};
use std::time::Instant;

use anyhow::{bail, Context, Result};

use crate::compress;
use crate::db::{Db, KIND_DIR, KIND_FILE, KIND_LINK, KIND_OTHER};
use crate::index::IndexStats;
use crate::view::View;

const MAGIC: u32 = 0x7371_7368; // "hsqs" little-endian
const META_SIZE: usize = 8192;
const UNCOMPRESSED_DATA: u32 = 0x0100_0000;

#[derive(Debug, Clone)]
pub struct Inode {
    pub ino: u32,
    pub typ: u16,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub mtime: i64,
    pub size: u64,
    // dir
    pub dir_start_block: u32,
    pub dir_offset: u16,
    // file
    pub blocks_start: u64,
    pub fragment: u32,
    pub block_offset: u32,
    pub block_sizes: Vec<u32>,
    pub sparse: u64,
    // symlink
    pub target: Vec<u8>,
    pub nlink: u32,
}

impl Inode {
    pub fn kind(&self) -> u8 {
        match self.typ {
            1 | 8 => KIND_DIR,
            2 | 9 => KIND_FILE,
            3 | 10 => KIND_LINK,
            _ => KIND_OTHER,
        }
    }
    pub fn perms(&self) -> u32 {
        (self.mode & 0x0FFF) as u32
    }
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub ino: u32,
    pub typ: u16,
    pub inode_ref: u64,
}

pub struct SquashFs<'a> {
    view: View<'a>,
    block_size: u32,
    comp: u16,
    inode_count: u32,
    fragment_count: u32,
    root_ref: u64,
    inode_table_start: u64,
    dir_table_start: u64,
    frag_table_start: u64,
    ids: Vec<u32>,
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7],
    ])
}

struct MetaCursor<'a, 'b> {
    fs: &'a SquashFs<'b>,
    table_start: u64,
    /// Offset header blok metadata saat ini relatif terhadap table_start.
    block_off: u64,
    next_off: u64,
    buf: Vec<u8>,
    pos: usize,
}

impl<'a, 'b> MetaCursor<'a, 'b> {
    fn new(fs: &'a SquashFs<'b>, table_start: u64) -> Result<Self> {
        let mut c = Self {
            fs,
            table_start,
            block_off: 0,
            next_off: 0,
            buf: Vec::new(),
            pos: 0,
        };
        c.load()?;
        Ok(c)
    }

    fn at(fs: &'a SquashFs<'b>, table_start: u64, block_off: u64, offset: usize) -> Result<Self> {
        let mut c = Self {
            fs,
            table_start,
            block_off,
            next_off: block_off,
            buf: Vec::new(),
            pos: 0,
        };
        c.load()?;
        if offset > c.buf.len() {
            bail!(
                "squashfs: offset inode {offset} melewati blok metadata ({} byte)",
                c.buf.len()
            );
        }
        c.pos = offset;
        Ok(c)
    }

    fn load(&mut self) -> Result<()> {
        let abs = self.table_start + self.next_off;
        self.block_off = self.next_off;
        let (data, next_abs) = self.fs.read_meta_at(abs)?;
        if next_abs < self.table_start {
            bail!("squashfs: invalid metadata block position");
        }
        self.next_off = next_abs - self.table_start;
        self.buf = data;
        self.pos = 0;
        Ok(())
    }

    fn ensure(&mut self) -> Result<()> {
        let mut guard = 0;
        while self.pos >= self.buf.len() {
            self.load()?;
            guard += 1;
            if guard > 4 {
                bail!("squashfs: repeated empty metadata block");
            }
        }
        Ok(())
    }

    fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            self.ensure()?;
            let take = (n - out.len()).min(self.buf.len() - self.pos);
            out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
        }
        Ok(out)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(le16(&self.read_bytes(2)?, 0))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(le32(&self.read_bytes(4)?, 0))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(le64(&self.read_bytes(8)?, 0))
    }
}

impl<'a> SquashFs<'a> {
    pub fn open(view: View<'a>) -> Result<Self> {
        if view.size < 96 {
            bail!("squashfs: volume is too small");
        }
        let mut sb = [0u8; 96];
        view.read_exact(0, &mut sb)
            .context("squashfs: failed to read superblock")?;
        if le32(&sb, 0) != MAGIC {
            bail!("squashfs: magic is not hsqs");
        }
        let major = le16(&sb, 28);
        let minor = le16(&sb, 30);
        if major != 4 {
            bail!("squashfs: version {major}.{minor} is not supported yet (only 4.0)");
        }
        let inode_count = le32(&sb, 4);
        let block_size = le32(&sb, 12);
        if block_size < 4096 || block_size > (1 << 20) || !block_size.is_power_of_two() {
            bail!("squashfs: invalid block_size {block_size}");
        }
        let fragment_count = le32(&sb, 16);
        let comp = le16(&sb, 20);
        if !matches!(comp, 1 | 4 | 5 | 6) {
            bail!("squashfs: compression id {comp} is not supported yet");
        }
        let root_ref = le64(&sb, 32);
        let inode_table_start = le64(&sb, 64);
        let dir_table_start = le64(&sb, 72);
        let frag_table_start = le64(&sb, 80);
        let id_table_start = le64(&sb, 48);
        let id_count = le16(&sb, 26) as usize;

        let mut fs = Self {
            view,
            block_size,
            comp,
            inode_count,
            fragment_count,
            root_ref,
            inode_table_start,
            dir_table_start,
            frag_table_start,
            ids: Vec::new(),
        };
        fs.load_ids(id_table_start, id_count);
        Ok(fs)
    }

    fn decompress(&self, data: &[u8], out_size: usize) -> Result<Vec<u8>> {
        match self.comp {
            1 => compress::zlib_block(data, out_size),
            4 => compress::xz_block(data),
            5 => compress::lz4_block(data, out_size),
            6 => {
                let d = compress::zstd_block(data)?;
                if d.len() > out_size.max(META_SIZE) && out_size != 0 && d.len() > out_size * 2 {
                    // Data block zstd seharusnya <= block_size; metadata <= 8192.
                }
                Ok(d)
            }
            c => bail!("squashfs: compression {c} is not supported yet"),
        }
    }

    /// Baca satu blok metadata pada offset absolut `abs` di dalam image.
    /// Mengembalikan isi terdekompresi dan offset absolut blok berikutnya.
    fn read_meta_at(&self, abs: u64) -> Result<(Vec<u8>, u64)> {
        if abs + 2 > self.view.size {
            bail!("squashfs: metadata block is outside the image (offset {abs})");
        }
        let mut hdr = [0u8; 2];
        self.view
            .read_exact(abs, &mut hdr)
            .with_context(|| format!("squashfs: failed to read metadata header at {abs}"))?;
        let h = le16(&hdr, 0);
        let stored = (h & 0x7FFF) as usize;
        let uncompressed = h & 0x8000 != 0;
        if stored == 0 || stored > META_SIZE + 64 {
            bail!("squashfs: invalid metadata block size {stored} at {abs}");
        }
        if abs + 2 + stored as u64 > self.view.size {
            bail!("squashfs: truncated metadata block at {abs}");
        }
        let mut raw = vec![0u8; stored];
        self.view
            .read_exact(abs + 2, &mut raw)
            .with_context(|| format!("squashfs: failed to read metadata block at {abs}"))?;
        let data = if uncompressed {
            raw
        } else {
            self.decompress(&raw, META_SIZE)
                .with_context(|| format!("squashfs: metadata decompression failed at {abs}"))?
        };
        if data.len() > META_SIZE {
            bail!("squashfs: blok metadata > 8192 byte");
        }
        Ok((data, abs + 2 + stored as u64))
    }

    fn load_ids(&mut self, id_table_start: u64, id_count: usize) {
        if id_count == 0 || id_table_start == u64::MAX || id_table_start >= self.view.size {
            return;
        }
        // Tabel id: array pointer u64 ke blok metadata berisi u32 id.
        let ptr_count = id_count.div_ceil(META_SIZE / 4);
        let mut ids = Vec::with_capacity(id_count);
        for b in 0..ptr_count {
            let mut p = [0u8; 8];
            let off = id_table_start + (b as u64) * 8;
            if self.view.read_exact(off, &mut p).is_err() {
                break;
            }
            let block_ptr = le64(&p, 0);
            let Ok((data, _)) = self.read_meta_at(block_ptr) else {
                break;
            };
            let n = (data.len() / 4).min(id_count - ids.len());
            for i in 0..n {
                ids.push(le32(&data, i * 4));
            }
            if ids.len() >= id_count {
                break;
            }
        }
        self.ids = ids;
    }

    fn uid(&self, idx: u16) -> u32 {
        self.ids.get(idx as usize).copied().unwrap_or(0)
    }

    /// Parse inode di posisi cursor saat ini. `ref_` adalah referensi inode
    /// (block_off << 16 | offset) yang dipakai untuk mencatat posisi awal.
    fn parse_inode(&self, cur: &mut MetaCursor<'_, '_>, ref_: u64) -> Result<Inode> {
        let _ = ref_;
        let typ = cur.u16()?;
        let mode = cur.u16()?;
        let uid_idx = cur.u16()?;
        let gid_idx = cur.u16()?;
        let mtime = cur.u32()? as i64;
        let ino = cur.u32()?;
        let mut inode = Inode {
            ino,
            typ,
            mode,
            uid: self.uid(uid_idx),
            gid: self.uid(gid_idx),
            mtime,
            size: 0,
            dir_start_block: 0,
            dir_offset: 0,
            blocks_start: 0,
            fragment: u32::MAX,
            block_offset: 0,
            block_sizes: Vec::new(),
            sparse: 0,
            target: Vec::new(),
            nlink: 1,
        };
        match typ {
            1 => {
                inode.dir_start_block = cur.u32()?;
                inode.nlink = cur.u32()?;
                inode.size = cur.u16()? as u64;
                inode.dir_offset = cur.u16()?;
                let _parent = cur.u32()?;
            }
            8 => {
                inode.nlink = cur.u32()?;
                inode.size = cur.u32()? as u64;
                inode.dir_start_block = cur.u32()?;
                let _parent = cur.u32()?;
                let _icount = cur.u16()?;
                inode.dir_offset = cur.u16()?;
                let _xattr = cur.u32()?;
            }
            2 => {
                inode.blocks_start = cur.u32()? as u64;
                inode.fragment = cur.u32()?;
                inode.block_offset = cur.u32()?;
                inode.size = cur.u32()? as u64;
                self.read_block_sizes(cur, &mut inode)?;
            }
            9 => {
                inode.blocks_start = cur.u64()?;
                inode.size = cur.u64()?;
                inode.sparse = cur.u64()?;
                inode.nlink = cur.u32()?;
                inode.fragment = cur.u32()?;
                inode.block_offset = cur.u32()?;
                let _xattr = cur.u32()?;
                self.read_block_sizes(cur, &mut inode)?;
            }
            3 | 10 => {
                inode.nlink = cur.u32()?;
                let sz = cur.u32()? as usize;
                if sz > 64 * 1024 {
                    bail!("squashfs: symlink is too long ({sz})");
                }
                inode.target = cur.read_bytes(sz)?;
                inode.size = sz as u64;
                if typ == 10 {
                    let _xattr = cur.u32()?;
                }
            }
            4 | 5 | 11 | 12 => {
                inode.nlink = cur.u32()?;
                let _rdev = cur.u32()?;
                if typ >= 11 {
                    let _xattr = cur.u32()?;
                }
            }
            6 | 7 | 13 | 14 => {
                inode.nlink = cur.u32()?;
                if typ >= 13 {
                    let _xattr = cur.u32()?;
                }
            }
            other => bail!("squashfs: unknown inode type {other} (ino {ino})"),
        }
        Ok(inode)
    }

    fn read_block_sizes(&self, cur: &mut MetaCursor<'_, '_>, inode: &mut Inode) -> Result<()> {
        if inode.size == 0 {
            return Ok(());
        }
        let bs = self.block_size as u64;
        let nblocks = if inode.fragment == u32::MAX {
            inode.size.div_ceil(bs)
        } else {
            inode.size / bs
        } as usize;
        if nblocks > (1 << 28) {
            bail!("squashfs: file is too large ({} blocks)", nblocks);
        }
        inode.block_sizes.reserve(nblocks);
        let raw = cur.read_bytes(nblocks * 4)?;
        for i in 0..nblocks {
            inode.block_sizes.push(le32(&raw, i * 4));
        }
        Ok(())
    }

    fn read_inode_at(&self, ref_: u64) -> Result<Inode> {
        let block_off = ref_ >> 16;
        let offset = (ref_ & 0xFFFF) as usize;
        let mut cur = MetaCursor::at(self, self.inode_table_start, block_off, offset)?;
        self.parse_inode(&mut cur, ref_)
    }

    fn read_dir_entries(&self, dir: &Inode) -> Result<Vec<DirEntry>> {
        let total = dir.size as usize;
        if total < 3 {
            return Ok(Vec::new());
        }
        let data_len = total - 3;
        let mut cur = MetaCursor::at(
            self,
            self.dir_table_start,
            dir.dir_start_block as u64,
            dir.dir_offset as usize,
        )?;
        let mut consumed = 0usize;
        let mut out = Vec::new();
        while consumed + 12 <= data_len {
            let h = cur.read_bytes(12)?;
            consumed += 12;
            let count = le32(&h, 0) as usize + 1;
            let start_block = le32(&h, 4) as u64;
            let inode_number = le32(&h, 8) as i64;
            if count > 1 << 20 {
                bail!("squashfs: invalid directory entry count ({count})");
            }
            for _ in 0..count {
                if consumed + 8 > data_len {
                    break;
                }
                let e = cur.read_bytes(8)?;
                consumed += 8;
                let e_off = le16(&e, 0) as u64;
                let ino_off = le16(&e, 2) as i16 as i64;
                let typ = le16(&e, 4);
                let name_len = le16(&e, 6) as usize + 1;
                if consumed + name_len > data_len {
                    break;
                }
                let name_raw = cur.read_bytes(name_len)?;
                consumed += name_len;
                let name = String::from_utf8_lossy(&name_raw).to_string();
                if name.is_empty() || name == "." || name == ".." {
                    continue;
                }
                out.push(DirEntry {
                    name,
                    ino: (inode_number + ino_off) as u32,
                    typ,
                    inode_ref: (start_block << 16) | e_off,
                });
            }
        }
        Ok(out)
    }

    fn read_fragment(&self, frag_idx: u32, block_offset: u32, want: usize) -> Result<Vec<u8>> {
        if frag_idx >= self.fragment_count {
            bail!("squashfs: fragment index {frag_idx} is out of range");
        }
        let ptr_count = self.fragment_count.div_ceil(META_SIZE as u32 / 16);
        let _ = ptr_count;
        let per_block = META_SIZE / 16; // 512 entri per blok metadata
        let blk_idx = frag_idx as usize / per_block;
        let mut p = [0u8; 8];
        let ptr_off = self.frag_table_start + blk_idx as u64 * 8;
        self.view
            .read_exact(ptr_off, &mut p)
            .context("squashfs: failed to read fragment table pointer")?;
        let meta_ptr = le64(&p, 0);
        let (data, _) = self.read_meta_at(meta_ptr)?;
        let idx = frag_idx as usize % per_block;
        if idx * 16 + 16 > data.len() {
            bail!("squashfs: fragment entry is outside the metadata block");
        }
        let ent = &data[idx * 16..idx * 16 + 16];
        let start_block = le64(ent, 0);
        let size_field = le32(ent, 8);
        let uncompressed = size_field & UNCOMPRESSED_DATA != 0;
        let stored = (size_field & 0x00FF_FFFF) as usize;
        if stored == 0 || start_block + stored as u64 > self.view.size {
            bail!("squashfs: invalid fragment data");
        }
        let mut raw = vec![0u8; stored];
        self.view
            .read_exact(start_block, &mut raw)
            .context("squashfs: failed to read fragment block")?;
        let full = if uncompressed {
            raw
        } else {
            self.decompress(&raw, self.block_size as usize)?
        };
        let start = block_offset as usize;
        if start > full.len() {
            return Ok(Vec::new());
        }
        let n = want.min(full.len() - start);
        Ok(full[start..start + n].to_vec())
    }

    fn read_inode_head(&self, inode: &Inode, max: usize) -> Result<Vec<u8>> {
        match inode.kind() {
            KIND_LINK => {
                let n = inode.target.len().min(max);
                Ok(inode.target[..n].to_vec())
            }
            KIND_FILE => {
                if max == 0 || inode.size == 0 {
                    return Ok(Vec::new());
                }
                let want = inode.size.min(max as u64) as usize;
                let bs = self.block_size as u64;
                let mut out = Vec::with_capacity(want);
                let mut file_off = 0u64;
                let mut disk_off = inode.blocks_start;
                let full_blocks = inode.block_sizes.len();
                for (i, &field) in inode.block_sizes.iter().enumerate() {
                    if out.len() >= want {
                        break;
                    }
                    let uncompressed = field & UNCOMPRESSED_DATA != 0;
                    let stored = (field & 0x00FF_FFFF) as usize;
                    let this_block_out = (inode.size - file_off).min(bs) as usize;
                    if stored == 0 {
                        // Blok sparse: nol.
                        let n = this_block_out.min(want - out.len());
                        out.resize(out.len() + n, 0);
                    } else {
                        if disk_off + stored as u64 > self.view.size {
                            bail!("squashfs: data block of file {i} is outside the image");
                        }
                        let mut raw = vec![0u8; stored];
                        self.view
                            .read_exact(disk_off, &mut raw)
                            .with_context(|| format!("squashfs: failed to read data block of file {i}"))?;
                        let data = if uncompressed {
                            raw
                        } else {
                            self.decompress(&raw, this_block_out.max(4096))?
                        };
                        let n = data.len().min(want - out.len());
                        out.extend_from_slice(&data[..n]);
                    }
                    disk_off += stored as u64;
                    file_off += bs;
                }
                let _ = full_blocks;
                // Ekor file ada di fragmen.
                if out.len() < want && inode.fragment != u32::MAX {
                    let tail_off = file_off as usize;
                    if tail_off <= want {
                        let remaining = want - tail_off;
                        let frag = self.read_fragment(inode.fragment, inode.block_offset, remaining)?;
                        out.extend_from_slice(&frag);
                    }
                }
                let n = out.len().min(want);
                out.truncate(n);
                // Kalau file sparse/tidak lengkap, padding nol sampai ukuran head.
                if out.len() < want && inode.size >= want as u64 {
                    out.resize(want, 0);
                }
                Ok(out)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// Telusuri pohon direktori dari root secara streaming.
    pub fn walk_each<F: FnMut(Inode, String, String, u8, bool)>(&self, mut f: F) -> Result<()> {
        let root = self
            .read_inode_at(self.root_ref)
            .context("squashfs: failed to read root inode")?;
        f(
            root.clone(),
            String::new(),
            "/".to_string(),
            KIND_DIR,
            false,
        );
        let mut queue: VecDeque<(u64, String)> = VecDeque::new();
        queue.push_back((self.root_ref, "/".to_string()));
        let mut visited_dirs: HashSet<u64> = HashSet::new();
        visited_dirs.insert(self.root_ref);

        while let Some((dir_ref, dir_path)) = queue.pop_front() {
            let dir = match self.read_inode_at(dir_ref) {
                Ok(i) => i,
                Err(_) => continue,
            };
            let entries = match self.read_dir_entries(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for e in entries {
                let inode = match self.read_inode_at(e.inode_ref) {
                    Ok(i) => i,
                    Err(_) => continue,
                };
                let path = if dir_path == "/" {
                    format!("/{}", e.name)
                } else {
                    format!("{}/{}", dir_path, e.name)
                };
                let kind = inode.kind();
                f(inode, dir_path.clone(), path.clone(), kind, false);
                if kind == KIND_DIR && visited_dirs.insert(e.inode_ref) {
                    queue.push_back((e.inode_ref, path));
                }
            }
        }
        Ok(())
    }
}

pub fn index_squashfs(db: &mut Db, volume_id: i64, view: View<'_>) -> Result<IndexStats> {
    let t0 = Instant::now();
    let fs = SquashFs::open(view)?;
    let mut stats = IndexStats::default();
    let tx = db.conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO node(volume_id, inode, parent_path, path, name, kind, size, mode,
                              uid, gid, atime, mtime, ctime, crtime, deleted)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,?11,?11,?12)",
        )?;
        let mut db_err: Option<anyhow::Error> = None;
        fs.walk_each(|inode, parent, path, kind, deleted| {
            if db_err.is_some() {
                return;
            }
            let name = if path == "/" {
                "/".to_string()
            } else {
                path.rsplit('/').next().unwrap_or(&path).to_string()
            };
            let size = if kind == KIND_FILE || kind == KIND_LINK {
                inode.size as i64
            } else {
                0
            };
            stats.entries += 1;
            match kind {
                KIND_DIR => stats.dirs += 1,
                KIND_FILE => stats.files += 1,
                _ => {}
            }
            if deleted {
                stats.deleted += 1;
            }
            if let Err(err) = stmt.execute(rusqlite::params![
                volume_id,
                inode.ino as i64,
                parent,
                path,
                name,
                kind,
                size,
                inode.perms() as i64,
                inode.uid as i64,
                inode.gid as i64,
                inode.mtime,
                deleted as i64
            ]) {
                db_err = Some(err.into());
            }
        })?;
        if let Some(err) = db_err {
            return Err(err);
        }
    }
    tx.commit()?;
    stats.elapsed_ms = t0.elapsed().as_millis();
    Ok(stats)
}

/// Baca isi file squashfs berdasarkan nomor inode (DB `node.inode`).
pub fn read_node(view: &View<'_>, ino: i64, max: usize) -> Result<Vec<u8>> {
    let fs = SquashFs::open(view.clone())?;
    let want = ino as u32;
    let mut cur = MetaCursor::new(&fs, fs.inode_table_start)?;
    for _ in 0..fs.inode_count {
        // Pastikan posisi tetap di blok yang ada sebelum mencatat ref.
        cur.ensure()?;
        let ref_ = (cur.block_off << 16) | cur.pos as u64;
        let inode = fs.parse_inode(&mut cur, ref_)?;
        if inode.ino == want {
            return fs.read_inode_head(&inode, max);
        }
    }
    bail!("squashfs: inode {ino} not found")
}

/// Baca isi beberapa file squashfs sekaligus: scan tabel inode sekali saja.
/// Mengembalikan peta inode_number -> isi (maks `max` byte).
pub fn read_many(
    view: &View<'_>,
    inos: &HashSet<u32>,
    max: usize,
) -> Result<std::collections::HashMap<u32, Vec<u8>>> {
    use std::collections::HashMap;
    let fs = SquashFs::open(view.clone())?;
    let mut out = HashMap::new();
    if inos.is_empty() {
        return Ok(out);
    }
    let mut cur = MetaCursor::new(&fs, fs.inode_table_start)?;
    for _ in 0..fs.inode_count {
        cur.ensure()?;
        let ref_ = (cur.block_off << 16) | cur.pos as u64;
        let inode = fs.parse_inode(&mut cur, ref_)?;
        if inos.contains(&inode.ino) && inode.kind() == KIND_FILE {
            if let Ok(data) = fs.read_inode_head(&inode, max) {
                out.insert(inode.ino, data);
            }
        }
    }
    Ok(out)
}
