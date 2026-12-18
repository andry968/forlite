//! LVM2 physical volume: baca label PV, metadata area, lalu uraikan teks
//! metadata VG untuk memetakan logical volume ke segmen fisik (extent) di
//! dalam image. LV hasilnya menjadi volume biasa lewat `View` bermemet.

use anyhow::{bail, Context, Result};

use crate::image::Image;
use crate::view::{Segment, View};

const LABEL_SCAN: usize = 4096;
const MDA_MAGIC: &[u8; 16] = b" LVM2 x[5A%r0N*>";

#[derive(Debug, Clone)]
pub struct LvInfo {
    pub name: String,
    pub size: u64,
    pub segments: Vec<Segment>,
    pub extents: u64,
}

#[derive(Debug, Clone)]
enum Val {
    Str(String),
    Int(i64),
    List(Vec<Val>),
    Map(Vec<(String, Val)>),
}

impl Val {
    fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            Val::Int(n) => Some(*n),
            _ => None,
        }
    }
    fn as_list(&self) -> Option<&[Val]> {
        match self {
            Val::List(l) => Some(l),
            _ => None,
        }
    }
    fn as_map(&self) -> Option<&[(String, Val)]> {
        match self {
            Val::Map(m) => Some(m),
            _ => None,
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, i: 0 }
    }
    fn ws(&mut self) {
        loop {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.i < self.b.len() && self.b[self.i] == b'#' {
                while self.i < self.b.len() && self.b[self.i] != b'\n' {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.b.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> Result<String> {
        self.ws();
        let start = self.i;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'+' | b'/') {
                self.i += 1;
            } else {
                break;
            }
        }
        if self.i == start {
            bail!("lvm: token tak terduga di offset {}", self.i);
        }
        Ok(String::from_utf8_lossy(&self.b[start..self.i]).to_string())
    }
    fn string(&mut self) -> Result<String> {
        if !self.eat(b'"') {
            bail!("lvm: diharapkan string di offset {}", self.i);
        }
        let start = self.i;
        while self.i < self.b.len() && self.b[self.i] != b'"' {
            self.i += 1;
        }
        if self.i >= self.b.len() {
            bail!("lvm: string tidak ditutup");
        }
        let s = String::from_utf8_lossy(&self.b[start..self.i]).to_string();
        self.i += 1;
        Ok(s)
    }
    fn value(&mut self) -> Result<Val> {
        match self.peek() {
            Some(b'"') => Ok(Val::Str(self.string()?)),
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    if self.eat(b']') {
                        break;
                    }
                    items.push(self.value()?);
                    if self.eat(b',') {
                        continue;
                    }
                    if !self.eat(b']') {
                        bail!("lvm: diharapkan ',' atau ']' di offset {}", self.i);
                    }
                    break;
                }
                Ok(Val::List(items))
            }
            Some(c) if c.is_ascii_digit() || c == b'-' => {
                let w = self.word()?;
                let n: i64 = w.parse().with_context(|| format!("lvm: angka rusak `{w}`"))?;
                Ok(Val::Int(n))
            }
            Some(_) => Ok(Val::Str(self.word()?)),
            None => bail!("lvm: nilai tak terduga (EOF)"),
        }
    }
    fn map_body(&mut self) -> Result<Val> {
        let mut items = Vec::new();
        loop {
            if self.eat(b'}') {
                break;
            }
            if self.peek().is_none() {
                bail!("lvm: peta tidak ditutup");
            }
            let key = if self.peek() == Some(b'"') {
                self.string()?
            } else {
                self.word()?
            };
            if self.eat(b'{') {
                let v = self.map_body()?;
                items.push((key, v));
            } else if self.eat(b'=') {
                let v = self.value()?;
                items.push((key, v));
            } else {
                bail!("lvm: diharapkan '=' atau '{{' setelah `{key}`");
            }
        }
        Ok(Val::Map(items))
    }
    fn root(&mut self) -> Result<Vec<(String, Val)>> {
        let mut items = Vec::new();
        loop {
            if self.peek().is_none() {
                break;
            }
            let key = self.word()?;
            if !self.eat(b'{') {
                // Skip pasangan di luar blok (jarang).
                bail!("lvm: diharapkan '{{' setelah `{key}`");
            }
            let v = self.map_body()?;
            items.push((key, v));
        }
        Ok(items)
    }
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

struct Locn {
    offset: u64,
    size: u64,
}

fn find_label(view: &View<'_>) -> Result<Vec<u8>> {
    let n = (view.size as usize).min(LABEL_SCAN);
    let mut buf = vec![0u8; n];
    view.read_exact(0, &mut buf).context("lvm: gagal membaca label")?;
    let mut sector = None;
    let mut off = 0usize;
    while off + 512 <= buf.len() {
        if &buf[off..off + 8] == b"LABELONE" {
            sector = Some(off);
            break;
        }
        off += 512;
    }
    let Some(off) = sector else {
        bail!("lvm: label LABELONE tidak ditemukan");
    };
    let sector = buf[off..off + 512].to_vec();
    let _ = sector;
    Ok(buf)
}

fn parse_meta(vg: &[(String, Val)], pv_uuid: &str) -> Result<Vec<LvInfo>> {
    let mut out = Vec::new();
    let (vg_name, vgmap) = vg
        .iter()
        .find(|(_, v)| v.get("physical_volumes").is_some())
        .map(|(k, v)| (k.clone(), v))
        .context("lvm: tidak ada VG di metadata")?;
    let extent_size = vgmap
        .get("extent_size")
        .and_then(|v| v.as_int())
        .unwrap_or(8192)
        .max(1) as u64;
    let extent_bytes = extent_size * 512;

    // Cari pe_start PV yang cocok dengan UUID PV ini.
    let mut pe_start_bytes: Option<u64> = None;
    let mut pv_map: Vec<(String, u64, u64)> = Vec::new();
    if let Some(pvs) = vgmap.get("physical_volumes") {
        if let Some(m) = pvs.as_map() {
            for (id, body) in m {
                let pe_start = body
                    .get("pe_start")
                    .and_then(|v| v.as_int())
                    .unwrap_or(0)
                    .max(0) as u64
                    * 512;
                let dev_size = body
                    .get("dev_size")
                    .and_then(|v| v.as_int())
                    .unwrap_or(0)
                    .max(0) as u64;
                pv_map.push((id.clone(), pe_start, dev_size));
                if id == pv_uuid || pe_start_bytes.is_none() {
                    pe_start_bytes = Some(pe_start);
                }
            }
        }
    }
    let pe_start = pe_start_bytes.unwrap_or(0);
    let own = pv_map
        .iter()
        .find(|(id, _, _)| id == pv_uuid)
        .or_else(|| pv_map.first());
    let _ = own;

    let Some(lvs) = vgmap.get("logical_volumes").and_then(|v| v.as_map()) else {
        return Ok(out);
    };
    for (lv_name, lv) in lvs {
        // LV dengan status "VISIBLE" saja? Tetap sertakan hidden (mis. thin pool
        // tidak punya segment striped yang bisa dipetakan langsung).
        let mut segments: Vec<Segment> = Vec::new();
        let mut max_end = 0u64;
        let mut extents = 0u64;
        let mut supported = true;
        if let Some(m) = lv.as_map() {
            for (k, v) in m {
                if !k.starts_with("segment") || k == "segment_count" {
                    continue;
                }
                let typ = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                if typ != "striped" && typ != "linear" {
                    supported = false;
                    continue;
                }
                let start_extent = v
                    .get("start_extent")
                    .and_then(|x| x.as_int())
                    .unwrap_or(0)
                    .max(0) as u64;
                let extent_count = v
                    .get("extent_count")
                    .and_then(|x| x.as_int())
                    .unwrap_or(0)
                    .max(0) as u64;
                let stripe_count = v
                    .get("stripe_count")
                    .and_then(|x| x.as_int())
                    .unwrap_or(1)
                    .max(1) as u64;
                if stripe_count != 1 {
                    supported = false;
                    continue;
                }
                let Some(stripes) = v.get("stripes").and_then(|x| x.as_list()) else {
                    supported = false;
                    continue;
                };
                if stripes.len() < 2 {
                    supported = false;
                    continue;
                }
                let stripe_pv = stripes[0].as_str().unwrap_or("");
                let pe_idx = stripes[1].as_int().unwrap_or(-1);
                if pe_idx < 0 {
                    supported = false;
                    continue;
                }
                if stripe_pv != pv_uuid {
                    // Segment berada di PV lain (tidak ada di image ini):
                    // biarkan celah nol, tapi tetap hitung ukuran LV.
                    let voff = start_extent * extent_bytes;
                    let len = extent_count * extent_bytes;
                    max_end = max_end.max(voff + len);
                    extents += extent_count;
                    continue;
                }
                let voff = start_extent * extent_bytes;
                let len = extent_count * extent_bytes;
                let poff = pe_start + pe_idx as u64 * extent_bytes;
                segments.push(Segment { voff, len, poff });
                max_end = max_end.max(voff + len);
                extents += extent_count;
            }
        }
        if !supported && segments.is_empty() {
            // Tipe tidak didukung (thin, raid, mirror): lewati agar tidak
            // menghasilkan volume palsu berukuran 0.
            continue;
        }
        segments.sort_by_key(|s| s.voff);
        let name = format!("{vg_name}/{lv_name}");
        let _ = &mut out;
        out.push(LvInfo {
            name,
            size: max_end,
            segments,
            extents,
        });
    }
    Ok(out)
}

/// Baca semua logical volume dari sebuah PV (`view` = volume PV itu sendiri).
pub fn logical_volumes(_img: &Image, view: &View<'_>) -> Result<Vec<LvInfo>> {
    let buf = find_label(view)?;
    let mut label_off = 0usize;
    while label_off + 512 <= buf.len() {
        if &buf[label_off..label_off + 8] == b"LABELONE" {
            break;
        }
        label_off += 512;
    }
    let lab = &buf[label_off..label_off + 512];
    if &lab[24..32] != b"LVM2 001" {
        bail!(
            "lvm: tipe label bukan LVM2 001 ({:?})",
            String::from_utf8_lossy(&lab[24..32])
        );
    }
    let offset_xl = le32(lab, 20) as usize;
    let ph_off = label_off + offset_xl;
    if ph_off + 40 > buf.len() {
        bail!("lvm: pv_header di luar label");
    }
    let ph = &buf[ph_off..];
    let pv_uuid = String::from_utf8_lossy(&ph[..32])
        .trim_end_matches(|c: char| c == '\0' || c == ' ')
        .to_string();
    let mut p = 40usize; // uuid 32 + device_size 8
    // data areas
    while p + 16 <= ph.len() {
        let off = le64(ph, p);
        let size = le64(ph, p + 8);
        p += 16;
        if off == 0 && size == 0 {
            break;
        }
    }
    // metadata areas
    let mut metas: Vec<Locn> = Vec::new();
    while p + 16 <= ph.len() {
        let off = le64(ph, p);
        let size = le64(ph, p + 8);
        p += 16;
        if off == 0 && size == 0 {
            break;
        }
        metas.push(Locn { offset: off, size });
    }
    if metas.is_empty() {
        bail!("lvm: PV tidak punya metadata area");
    }
    for mda in &metas {
        if mda.offset + 512 > view.size || mda.size < 512 {
            continue;
        }
        let mut hdr = [0u8; 512];
        if view.read_exact(mda.offset, &mut hdr).is_err() {
            continue;
        }
        if &hdr[4..20] != MDA_MAGIC {
            continue;
        }
        let version = le32(&hdr, 20);
        if version != 1 {
            continue;
        }
        // raw_locn mulai offset 40: offset u64, size u64, checksum u32, flags u32
        let mut rp = 40usize;
        while rp + 24 <= hdr.len() {
            let roff = le64(&hdr, rp);
            let rsize = le64(&hdr, rp + 8);
            let flags = le32(&hdr, rp + 20);
            rp += 24;
            if roff == 0 && rsize == 0 {
                break;
            }
            if flags & 1 != 0 {
                // RAW_LOCN_IGNORED
                continue;
            }
            if rsize == 0 || rsize > 64 << 20 {
                continue;
            }
            let mut text = vec![0u8; rsize as usize];
            if view.read_exact(mda.offset + roff, &mut text).is_err() {
                continue;
            }
            let mut parser = Parser::new(&text);
            let vg = parser.root().context("lvm: parse metadata VG gagal")?;
            let lvs = parse_meta(&vg, &pv_uuid)?;
            if !lvs.is_empty() {
                return Ok(lvs);
            }
        }
    }
    let _ = le16(&buf, 0);
    bail!("lvm: tidak menemukan metadata VG yang valid")
}
