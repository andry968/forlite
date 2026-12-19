//! Dukungan LUKS1/LUKS2: parse header, unlock keyslot dengan passphrase,
//! dan dekripsi data payload langsung di atas `View`.
//!
//! Passphrase dan master key tidak pernah ditulis ke DB; `CryptCtx` hanya
//! hidup di memori (CLI per proses, server di cache memori).

use std::sync::Arc;

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256};
use anyhow::{bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use zeroize::Zeroizing;

use crate::view::View;

const LUKS1_ACTIVE: u32 = 0x00AC_71F3;
const LUKS_SECTOR: usize = 512;

/// Metadata LUKS non-rahasia yang disimpan di kolom `volume.luks_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LuksMeta {
    pub version: u8,
    pub uuid: String,
    #[serde(default)]
    pub label: Option<String>,
    pub cipher: String,
    pub mode: String,
    pub key_size: usize,
    pub sector_size: usize,
    pub data_offset: u64,
    pub data_length: u64,
    pub iv_tweak: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashAlg {
    Sha1,
    Sha256,
    Sha512,
}

impl HashAlg {
    fn parse(name: &str) -> Result<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "sha1" => Ok(HashAlg::Sha1),
            "sha256" => Ok(HashAlg::Sha256),
            "sha512" => Ok(HashAlg::Sha512),
            other => bail!("hash LUKS `{other}` belum didukung"),
        }
    }

    fn size(self) -> usize {
        match self {
            HashAlg::Sha1 => 20,
            HashAlg::Sha256 => 32,
            HashAlg::Sha512 => 64,
        }
    }

    fn digest_parts(self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            HashAlg::Sha1 => {
                let mut h = Sha1::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            HashAlg::Sha256 => {
                let mut h = Sha256::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            HashAlg::Sha512 => {
                let mut h = Sha512::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
        }
    }

    fn pbkdf2(self, pass: &[u8], salt: &[u8], iter: u32, out: &mut [u8]) -> Result<()> {
        if iter == 0 {
            bail!("iterasi PBKDF2 0 tidak valid");
        }
        match self {
            HashAlg::Sha1 => pbkdf2::pbkdf2_hmac::<Sha1>(pass, salt, iter, out),
            HashAlg::Sha256 => pbkdf2::pbkdf2_hmac::<Sha256>(pass, salt, iter, out),
            HashAlg::Sha512 => pbkdf2::pbkdf2_hmac::<Sha512>(pass, salt, iter, out),
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
enum Kdf {
    Pbkdf2 {
        hash: HashAlg,
        iterations: u32,
    },
    Argon2 {
        alg: String,
        time: u32,
        memory_kib: u32,
        cpus: u32,
    },
}

impl Kdf {
    fn derive(&self, pass: &[u8], salt: &[u8], out: &mut [u8]) -> Result<()> {
        match self {
            Kdf::Pbkdf2 { hash, iterations } => hash.pbkdf2(pass, salt, *iterations, out),
            Kdf::Argon2 {
                alg,
                time,
                memory_kib,
                cpus,
            } => {
                let algorithm = match alg.as_str() {
                    "argon2i" => Algorithm::Argon2i,
                    "argon2id" => Algorithm::Argon2id,
                    other => bail!("KDF argon2 `{other}` belum didukung"),
                };
                let params = Params::new(
                    (*memory_kib).max(8),
                    (*time).max(1),
                    (*cpus).max(1),
                    Some(out.len()),
                )
                .map_err(|e| anyhow::anyhow!("parameter argon2 tidak valid: {e}"))?;
                let a2 = Argon2::new(algorithm, Version::V0x13, params);
                a2.hash_password_into(pass, salt, out)
                    .map_err(|e| anyhow::anyhow!("argon2 gagal: {e}"))?;
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone)]
enum KeySlot {
    Luks1 {
        iterations: u32,
        salt: [u8; 32],
        /// Offset material keyslot dalam satuan sektor 512 byte.
        key_material_sector: u64,
        stripes: u32,
    },
    Luks2 {
        id: String,
        key_size: usize,
        area_offset: u64,
        area_encryption: String,
        area_key_size: usize,
        af_stripes: u32,
        af_hash: HashAlg,
        kdf: Kdf,
        kdf_salt: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
struct Luks1Digest {
    salt: [u8; 32],
    iterations: u32,
    digest: [u8; 20],
}

#[derive(Debug, Clone)]
struct Luks2Digest {
    keyslots: Vec<String>,
    hash: HashAlg,
    iterations: u32,
    salt: Vec<u8>,
    digest: Vec<u8>,
}

/// Header LUKS yang sudah diparse (berisi parameter keyslot, tanpa kunci).
pub struct LuksHeader {
    pub meta: LuksMeta,
    slots: Vec<KeySlot>,
    luks1_hash: Option<HashAlg>,
    luks1_digest: Option<Luks1Digest>,
    luks2_digests: Vec<Luks2Digest>,
}

/// Hasil unlock: header + konteks cipher siap pakai untuk dekripsi data.
pub struct UnlockedLuks {
    pub header: LuksHeader,
    pub ctx: Arc<CryptCtx>,
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn af_size(key_size: usize, stripes: u32) -> usize {
    let raw = key_size.saturating_mul(stripes as usize);
    raw.div_ceil(LUKS_SECTOR) * LUKS_SECTOR
}

fn af_diffuse_in_place(hash: HashAlg, buf: &mut [u8]) {
    let ds = hash.size();
    let mut idx = 0u32;
    let mut off = 0usize;
    while off < buf.len() {
        let n = ds.min(buf.len() - off);
        let d = hash.digest_parts(&[&idx.to_be_bytes(), &buf[off..off + n]]);
        buf[off..off + n].copy_from_slice(&d[..n]);
        off += n;
        idx += 1;
    }
}

/// Diffuse satu blok AF (dipakai juga oleh pembuat fixture/test).
pub fn af_diffuse(hash_name: &str, buf: &mut [u8]) -> Result<()> {
    let h = HashAlg::parse(hash_name)?;
    af_diffuse_in_place(h, buf);
    Ok(())
}

fn af_merge(hash: HashAlg, data: &[u8], key_size: usize, stripes: u32) -> Result<Vec<u8>> {
    if stripes == 0 || key_size == 0 {
        bail!("parameter AF splitter tidak valid");
    }
    let need = key_size.saturating_mul(stripes as usize);
    if data.len() < need {
        bail!("data keyslot AF terlalu pendek");
    }
    let mut acc = vec![0u8; key_size];
    for i in 0..(stripes as usize - 1) {
        let block = &data[i * key_size..(i + 1) * key_size];
        for (a, b) in acc.iter_mut().zip(block.iter()) {
            *a ^= *b;
        }
        af_diffuse_in_place(hash, &mut acc);
    }
    let last = &data[(stripes as usize - 1) * key_size..stripes as usize * key_size];
    for (a, b) in acc.iter_mut().zip(last.iter()) {
        *a ^= *b;
    }
    Ok(acc)
}

/// Parse header LUKS1 atau LUKS2 dari awal `view` (view = container LUKS).
pub fn parse_header(view: &View<'_>) -> Result<LuksHeader> {
    let mut head = [0u8; 4096];
    view.read_exact(0, &mut head)
        .context("gagal membaca header LUKS")?;
    if &head[..6] != b"LUKS\xba\xbe" {
        bail!("bukan header LUKS (magic tidak cocok)");
    }
    let version = be16(&head[6..8]);
    match version {
        1 => parse_luks1(view, &head),
        2 => parse_luks2(view, &head),
        other => bail!("LUKS versi {other} belum didukung"),
    }
}

fn parse_luks1(view: &View<'_>, head: &[u8; 4096]) -> Result<LuksHeader> {
    let cipher = cstr(&head[8..40]).to_ascii_lowercase();
    let mode = cstr(&head[40..72]).to_ascii_lowercase();
    let hash_name = cstr(&head[72..104]);
    let hash = HashAlg::parse(&hash_name)?;
    let payload_offset = be32(&head[104..108]) as u64 * 512;
    let key_bytes = be32(&head[108..112]) as usize;
    if key_bytes == 0 || key_bytes > 256 {
        bail!("ukuran master key LUKS1 tidak valid: {key_bytes}");
    }
    let mut mk_digest = [0u8; 20];
    mk_digest.copy_from_slice(&head[112..132]);
    let mut mk_salt = [0u8; 32];
    mk_salt.copy_from_slice(&head[132..164]);
    let mk_iter = be32(&head[164..168]);
    let uuid = cstr(&head[168..208]);

    let mut slots = Vec::new();
    for i in 0..8usize {
        let kb = &head[208 + i * 48..208 + (i + 1) * 48];
        let active = be32(&kb[0..4]);
        if active != LUKS1_ACTIVE {
            continue;
        }
        let iterations = be32(&kb[4..8]);
        let mut salt = [0u8; 32];
        salt.copy_from_slice(&kb[8..40]);
        let key_material_sector = be32(&kb[40..44]) as u64;
        let stripes = be32(&kb[44..48]);
        if stripes == 0 || iterations == 0 {
            continue;
        }
        slots.push(KeySlot::Luks1 {
            iterations,
            salt,
            key_material_sector,
            stripes,
        });
    }

    let data_length = view.size.saturating_sub(payload_offset);
    let meta = LuksMeta {
        version: 1,
        uuid,
        label: None,
        cipher,
        mode,
        key_size: key_bytes,
        sector_size: 512,
        data_offset: payload_offset,
        data_length,
        iv_tweak: 0,
    };
    Ok(LuksHeader {
        meta,
        slots,
        luks1_hash: Some(hash),
        luks1_digest: Some(Luks1Digest {
            salt: mk_salt,
            iterations: mk_iter,
            digest: mk_digest,
        }),
        luks2_digests: Vec::new(),
    })
}

fn json_u64(v: &serde_json::Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    v.as_str().and_then(|s| s.parse::<u64>().ok())
}

fn b64(s: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| anyhow::anyhow!("base64 LUKS tidak valid: {e}"))
}

fn parse_luks2(view: &View<'_>, head: &[u8; 4096]) -> Result<LuksHeader> {
    let hdr_size = be64(&head[8..16]);
    if !(16384..=16 * 1024 * 1024).contains(&hdr_size) {
        bail!("ukuran header LUKS2 tidak wajar: {hdr_size}");
    }
    let mut full = vec![0u8; hdr_size as usize];
    view.read_exact(0, &mut full)
        .context("gagal membaca header LUKS2")?;
    let json_area = &full[4096..];
    let end = json_area
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(json_area.len());
    let json: serde_json::Value = serde_json::from_slice(&json_area[..end])
        .context("JSON metadata LUKS2 tidak bisa diparse")?;

    let uuid = cstr(&head[168..208]);
    let label_txt = cstr(&head[24..72]);
    let label = if label_txt.is_empty() {
        None
    } else {
        Some(label_txt)
    };

    // Segment 0 (atau segment pertama).
    let segments = json
        .get("segments")
        .and_then(|s| s.as_object())
        .context("LUKS2 tidak punya segments")?;
    let seg = segments
        .get("0")
        .or_else(|| segments.values().next())
        .context("LUKS2 segments kosong")?;
    let seg_type = seg.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if seg_type != "crypt" {
        bail!("segment LUKS2 tipe `{seg_type}` belum didukung");
    }
    let data_offset = seg
        .get("offset")
        .and_then(json_u64)
        .context("segment LUKS2 tanpa offset")?;
    let size_raw = seg
        .get("size")
        .and_then(|v| v.as_str())
        .unwrap_or("dynamic");
    let seg_size = if size_raw == "dynamic" {
        view.size.saturating_sub(data_offset)
    } else {
        size_raw
            .parse::<u64>()
            .unwrap_or_else(|_| view.size.saturating_sub(data_offset))
            .min(view.size.saturating_sub(data_offset))
    };
    let encryption = seg
        .get("encryption")
        .and_then(|v| v.as_str())
        .context("segment LUKS2 tanpa encryption")?
        .to_ascii_lowercase();
    let (cipher, mode) = encryption
        .split_once('-')
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .unwrap_or((encryption.clone(), String::new()));
    let sector_size = seg.get("sector_size").and_then(json_u64).unwrap_or(512) as usize;
    let iv_tweak = seg.get("iv_tweak").and_then(json_u64).unwrap_or(0);

    // Keyslots.
    let mut slots = Vec::new();
    let ks = json
        .get("keyslots")
        .and_then(|v| v.as_object())
        .context("LUKS2 tidak punya keyslots")?;
    let mut ids: Vec<&String> = ks.keys().collect();
    ids.sort_by_key(|s| s.parse::<u64>().unwrap_or(u64::MAX));
    for id in ids {
        let v = &ks[id];
        let ktype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        if ktype != "luks2" {
            continue;
        }
        let Some(af) = v.get("af") else {
            continue;
        };
        let af_type = af.get("type").and_then(|x| x.as_str()).unwrap_or("");
        if af_type != "luks1" {
            continue;
        }
        let af_stripes = af.get("stripes").and_then(json_u64).unwrap_or(0) as u32;
        let af_hash = match af.get("hash").and_then(|x| x.as_str()) {
            Some(h) => HashAlg::parse(h)?,
            None => HashAlg::Sha256,
        };
        let key_size = v.get("key_size").and_then(json_u64).unwrap_or(0) as usize;
        let Some(area) = v.get("area") else {
            continue;
        };
        if area.get("type").and_then(|x| x.as_str()).unwrap_or("") != "raw" {
            continue;
        }
        let area_offset = match area.get("offset").and_then(json_u64) {
            Some(x) => x,
            None => continue,
        };
        let area_encryption = area
            .get("encryption")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let area_key_size = area.get("key_size").and_then(json_u64).unwrap_or(0) as usize;
        let Some(kdf_v) = v.get("kdf") else {
            continue;
        };
        let kdf_type = kdf_v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        let salt_b64 = match kdf_v.get("salt").and_then(|x| x.as_str()) {
            Some(s) => s,
            None => continue,
        };
        let kdf_salt = match b64(salt_b64) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let kdf = match kdf_type {
            "pbkdf2" => {
                let hash = match kdf_v.get("hash").and_then(|x| x.as_str()) {
                    Some(h) => match HashAlg::parse(h) {
                        Ok(h) => h,
                        Err(_) => continue,
                    },
                    None => HashAlg::Sha256,
                };
                Kdf::Pbkdf2 {
                    hash,
                    iterations: kdf_v.get("iterations").and_then(json_u64).unwrap_or(0) as u32,
                }
            }
            "argon2i" | "argon2id" => Kdf::Argon2 {
                alg: kdf_type.to_string(),
                time: kdf_v.get("time").and_then(json_u64).unwrap_or(0) as u32,
                memory_kib: kdf_v.get("memory").and_then(json_u64).unwrap_or(0) as u32,
                cpus: kdf_v.get("cpus").and_then(json_u64).unwrap_or(1) as u32,
            },
            _ => continue,
        };
        if key_size == 0 || area_key_size == 0 || af_stripes == 0 || kdf_salt.is_empty() {
            continue;
        }
        slots.push(KeySlot::Luks2 {
            id: id.clone(),
            key_size,
            area_offset,
            area_encryption,
            area_key_size,
            af_stripes,
            af_hash,
            kdf,
            kdf_salt,
        });
    }

    // Digests PBKDF2.
    let mut digests = Vec::new();
    if let Some(dg) = json.get("digests").and_then(|v| v.as_object()) {
        for v in dg.values() {
            if v.get("type").and_then(|x| x.as_str()).unwrap_or("") != "pbkdf2" {
                continue;
            }
            let keyslots: Vec<String> = v
                .get("keyslots")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let hash = match v.get("hash").and_then(|x| x.as_str()) {
                Some(h) => match HashAlg::parse(h) {
                    Ok(h) => h,
                    Err(_) => continue,
                },
                None => HashAlg::Sha256,
            };
            let iterations = v.get("iterations").and_then(json_u64).unwrap_or(0) as u32;
            let salt = match v.get("salt").and_then(|x| x.as_str()) {
                Some(s) => match b64(s) {
                    Ok(x) => x,
                    Err(_) => continue,
                },
                None => continue,
            };
            let digest = match v.get("digest").and_then(|x| x.as_str()) {
                Some(s) => match b64(s) {
                    Ok(x) => x,
                    Err(_) => continue,
                },
                None => continue,
            };
            if iterations == 0 || salt.is_empty() || digest.is_empty() {
                continue;
            }
            digests.push(Luks2Digest {
                keyslots,
                hash,
                iterations,
                salt,
                digest,
            });
        }
    }

    if !sector_size.is_power_of_two() || !(512..=8192).contains(&sector_size) {
        bail!("sector_size LUKS2 tidak didukung: {sector_size}");
    }

    let meta = LuksMeta {
        version: 2,
        uuid,
        label,
        cipher,
        mode,
        key_size: slots
            .iter()
            .find_map(|s| match s {
                KeySlot::Luks2 { key_size, .. } => Some(*key_size),
                _ => None,
            })
            .unwrap_or(64),
        sector_size,
        data_offset,
        data_length: seg_size,
        iv_tweak,
    };
    Ok(LuksHeader {
        meta,
        slots,
        luks1_hash: None,
        luks1_digest: None,
        luks2_digests: digests,
    })
}

/// Parse header saja (untuk metadata volume terkunci).
pub fn read_meta(view: &View<'_>) -> Result<LuksMeta> {
    Ok(parse_header(view)?.meta)
}

/// Try unlock semua keyslot dengan passphrase; kembalikan kunci data + ctx.
pub fn unlock(view: &View<'_>, passphrase: &str) -> Result<UnlockedLuks> {
    let hdr = parse_header(view)?;
    let pass = passphrase.as_bytes();
    let mk: Zeroizing<Vec<u8>> = match hdr.meta.version {
        1 => unlock_luks1(view, &hdr, pass)?,
        2 => unlock_luks2(view, &hdr, pass)?,
        v => bail!("LUKS versi {v} belum didukung"),
    };
    let enc = format!("{}-{}", hdr.meta.cipher, hdr.meta.mode);
    let ctx = CryptCtx::new(&enc, &mk, hdr.meta.sector_size, hdr.meta.iv_tweak)?;
    Ok(UnlockedLuks {
        header: hdr,
        ctx: Arc::new(ctx),
    })
}

fn unlock_luks1(view: &View<'_>, hdr: &LuksHeader, pass: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let Some(mk_digest) = &hdr.luks1_digest else {
        bail!("header LUKS1 tanpa digest");
    };
    let hash = hdr.luks1_hash.context("header LUKS1 tanpa hash spec")?;
    let meta = &hdr.meta;
    let enc = format!("{}-{}", meta.cipher, meta.mode);
    for slot in &hdr.slots {
        let KeySlot::Luks1 {
            iterations,
            salt,
            key_material_sector,
            stripes,
            ..
        } = slot
        else {
            continue;
        };
        let mut derived = Zeroizing::new(vec![0u8; meta.key_size]);
        hash.pbkdf2(pass, salt, *iterations, &mut derived)?;
        let af_len = af_size(meta.key_size, *stripes);
        let mut buf = vec![0u8; af_len];
        if view
            .read_exact(key_material_sector * 512, &mut buf)
            .is_err()
        {
            continue;
        }
        // Area keyslot LUKS1 dienkripsi dengan cipher/mode header memakai derived key.
        let kctx = match CryptCtx::new(&enc, &derived, 512, 0) {
            Ok(c) => c,
            Err(e) => return Err(e),
        };
        for (i, chunk) in buf.chunks_exact_mut(512).enumerate() {
            kctx.decrypt_sector(i as u64, chunk)?;
        }
        let candidate = Zeroizing::new(af_merge(hash, &buf, meta.key_size, *stripes)?);
        let mut check = [0u8; 20];
        hash.pbkdf2(
            &candidate,
            &mk_digest.salt,
            mk_digest.iterations,
            &mut check,
        )?;
        if ct_eq(&check, &mk_digest.digest) {
            return Ok(candidate);
        }
    }
    bail!("passphrase LUKS salah (tidak ada keyslot yang cocok)")
}

fn unlock_luks2(view: &View<'_>, hdr: &LuksHeader, pass: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    for slot in &hdr.slots {
        let KeySlot::Luks2 {
            id,
            key_size,
            area_offset,
            area_encryption,
            area_key_size,
            af_stripes,
            af_hash,
            kdf,
            kdf_salt,
        } = slot
        else {
            continue;
        };
        let mut derived = Zeroizing::new(vec![0u8; *area_key_size]);
        kdf.derive(pass, kdf_salt, &mut derived)?;
        let af_len = af_size(*key_size, *af_stripes);
        let mut buf = vec![0u8; af_len];
        if view.read_exact(*area_offset, &mut buf).is_err() {
            continue;
        }
        let kctx = match CryptCtx::new(area_encryption, &derived, 512, 0) {
            Ok(c) => c,
            Err(e) => return Err(e),
        };
        for (i, chunk) in buf.chunks_exact_mut(512).enumerate() {
            kctx.decrypt_sector(i as u64, chunk)?;
        }
        let candidate = Zeroizing::new(af_merge(*af_hash, &buf, *key_size, *af_stripes)?);
        for d in &hdr.luks2_digests {
            if !d.keyslots.iter().any(|k| k == id) {
                continue;
            }
            let mut out = vec![0u8; d.digest.len()];
            d.hash.pbkdf2(&candidate, &d.salt, d.iterations, &mut out)?;
            if ct_eq(&out, &d.digest) {
                return Ok(candidate);
            }
        }
    }
    bail!("passphrase LUKS2 salah (tidak ada keyslot yang cocok)")
}

/// Buat View terdekripsi untuk data payload LUKS di atas `container`.
pub fn data_view<'a>(
    container: &View<'a>,
    meta: &LuksMeta,
    ctx: Arc<CryptCtx>,
) -> Result<View<'a>> {
    let total = container.size.saturating_sub(meta.data_offset);
    let len = if meta.data_length == 0 {
        total
    } else {
        meta.data_length.min(total)
    };
    if len == 0 {
        bail!("volume LUKS tidak punya ruang data");
    }
    Ok(container.shifted(meta.data_offset, len).with_crypt(ctx))
}

// ---------------------------------------------------------------------------
// Cipher
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Aes {
    A128(Aes128),
    A192(Aes192),
    A256(Aes256),
}

impl Aes {
    fn new(key: &[u8]) -> Result<Self> {
        Ok(match key.len() {
            16 => Aes::A128(Aes128::new(GenericArray::from_slice(key))),
            24 => Aes::A192(Aes192::new(GenericArray::from_slice(key))),
            32 => Aes::A256(Aes256::new(GenericArray::from_slice(key))),
            n => bail!("panjang kunci AES tidak didukung: {n} byte"),
        })
    }

    fn encrypt_block(&self, b: &mut [u8; 16]) {
        let mut g = GenericArray::clone_from_slice(b);
        match self {
            Aes::A128(c) => c.encrypt_block(&mut g),
            Aes::A192(c) => c.encrypt_block(&mut g),
            Aes::A256(c) => c.encrypt_block(&mut g),
        }
        b.copy_from_slice(&g);
    }

    fn decrypt_block(&self, b: &mut [u8; 16]) {
        let mut g = GenericArray::clone_from_slice(b);
        match self {
            Aes::A128(c) => c.decrypt_block(&mut g),
            Aes::A192(c) => c.decrypt_block(&mut g),
            Aes::A256(c) => c.decrypt_block(&mut g),
        }
        b.copy_from_slice(&g);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IvMode {
    Plain,
    Plain64,
    Plain64Be,
    EssivSha256,
}

#[derive(Clone, Copy, Debug)]
enum CipherMode {
    Xts(IvMode),
    Cbc(IvMode),
}

fn xts_mul_alpha(t: &mut [u8; 16]) {
    let mut carry = 0u8;
    for b in t.iter_mut() {
        let next = *b >> 7;
        *b = (*b << 1) | carry;
        carry = next;
    }
    if carry != 0 {
        t[0] ^= 0x87;
    }
}

/// Konteks cipher untuk satu volume LUKS (kunci di memori, di-zeroize saat drop).
#[derive(Clone)]
pub struct CryptCtx {
    mode: CipherMode,
    data_cipher: Aes,
    /// Dua cipher XTS (k1, k2) yang sudah di-key-schedule sekali saja.
    xts: Option<(Aes, Aes)>,
    tweak_or_essiv: Option<Aes>,
    key: Zeroizing<Vec<u8>>,
    sector_size: usize,
    iv_tweak: u64,
}

impl CryptCtx {
    /// `encryption` contoh: `aes-xts-plain64`, `aes-cbc-essiv:sha256`.
    pub fn new(encryption: &str, key: &[u8], sector_size: usize, iv_tweak: u64) -> Result<Self> {
        let enc = encryption.trim().to_ascii_lowercase();
        let (cipher, rest) = enc
            .split_once('-')
            .with_context(|| format!("spesifikasi cipher `{encryption}` tidak dikenal"))?;
        if cipher != "aes" {
            bail!("cipher `{cipher}` belum didukung (hanya aes)");
        }
        let (mode_base, iv_name) = rest
            .split_once('-')
            .with_context(|| format!("mode cipher `{rest}` tidak dikenal"))?;
        let iv = match iv_name {
            "plain" => IvMode::Plain,
            "plain64" => IvMode::Plain64,
            "plain64be" => IvMode::Plain64Be,
            "essiv:sha256" => IvMode::EssivSha256,
            other => bail!("IV mode `{other}` belum didukung"),
        };
        let mode = match mode_base {
            "xts" => {
                if matches!(iv, IvMode::EssivSha256) {
                    bail!("XTS dengan ESSIV tidak didukung");
                }
                if key.len() != 32 && key.len() != 64 {
                    bail!(
                        "AES-XTS butuh kunci 32 atau 64 byte, bukan {} byte",
                        key.len()
                    );
                }
                CipherMode::Xts(iv)
            }
            "cbc" => {
                if !matches!(key.len(), 16 | 24 | 32) {
                    bail!(
                        "AES-CBC butuh kunci 16/24/32 byte, bukan {} byte",
                        key.len()
                    );
                }
                // ESSIV key = sha256(kunci) (32 byte = AES-256), dibuat di bawah.
                CipherMode::Cbc(iv)
            }
            other => bail!("mode cipher `{other}` belum didukung"),
        };
        let (data_cipher, xts) = match mode {
            CipherMode::Xts(_) => {
                let half = key.len() / 2;
                let c1 = Aes::new(&key[..half])?;
                let c2 = Aes::new(&key[half..])?;
                (c1.clone(), Some((c1, c2)))
            }
            CipherMode::Cbc(_) => (Aes::new(key)?, None),
        };
        let tweak_or_essiv = match mode {
            CipherMode::Xts(_) => None,
            CipherMode::Cbc(IvMode::EssivSha256) => {
                let d = Sha256::digest(key);
                Some(Aes::new(&d)?)
            }
            CipherMode::Cbc(_) => None,
        };
        if !sector_size.is_power_of_two() || !(512..=8192).contains(&sector_size) {
            bail!("ukuran sektor {sector_size} tidak didukung");
        }
        Ok(Self {
            mode,
            data_cipher,
            xts,
            tweak_or_essiv,
            key: Zeroizing::new(key.to_vec()),
            sector_size,
            iv_tweak,
        })
    }

    pub fn sector_size(&self) -> usize {
        self.sector_size
    }

    pub fn key_size(&self) -> usize {
        self.key.len()
    }

    fn iv_bytes(&self, iv_sector: u64, iv_mode: IvMode) -> [u8; 16] {
        let mut iv = [0u8; 16];
        match iv_mode {
            IvMode::Plain => iv[..4].copy_from_slice(&(iv_sector as u32).to_le_bytes()),
            IvMode::Plain64 => iv[..8].copy_from_slice(&iv_sector.to_le_bytes()),
            IvMode::Plain64Be => iv[8..16].copy_from_slice(&iv_sector.to_be_bytes()),
            IvMode::EssivSha256 => {
                let mut s = [0u8; 16];
                s[..8].copy_from_slice(&iv_sector.to_le_bytes());
                if let Some(e) = &self.tweak_or_essiv {
                    e.encrypt_block(&mut s);
                }
                iv = s;
            }
        }
        iv
    }

    fn crypt_sectors_in_place(&self, sector: u64, buf: &mut [u8], encrypt: bool) -> Result<()> {
        if buf.len() % self.sector_size != 0 {
            bail!("panjang buffer bukan kelipatan ukuran sektor");
        }
        let sec = self.sector_size;
        for (i, chunk) in buf.chunks_exact_mut(sec).enumerate() {
            let iv_sector = self.iv_tweak.wrapping_add(sector.wrapping_add(i as u64));
            self.crypt_one_sector(iv_sector, chunk, encrypt)?;
        }
        Ok(())
    }

    fn crypt_one_sector(&self, iv_sector: u64, buf: &mut [u8], encrypt: bool) -> Result<()> {
        match self.mode {
            CipherMode::Xts(iv_mode) => {
                if buf.len() < 16 || buf.len() % 16 != 0 {
                    bail!("XTS butuh kelipatan 16 byte");
                }
                let (c1, c2) = self
                    .xts
                    .as_ref()
                    .context("konteks XTS tidak diinisialisasi")?;
                let iv = self.iv_bytes(iv_sector, iv_mode);
                let mut tweak = iv;
                c2.encrypt_block(&mut tweak);
                for block in buf.chunks_exact_mut(16) {
                    let mut b = [0u8; 16];
                    b.copy_from_slice(block);
                    for j in 0..16 {
                        b[j] ^= tweak[j];
                    }
                    if encrypt {
                        c1.encrypt_block(&mut b);
                    } else {
                        c1.decrypt_block(&mut b);
                    }
                    for j in 0..16 {
                        b[j] ^= tweak[j];
                    }
                    block.copy_from_slice(&b);
                    xts_mul_alpha(&mut tweak);
                }
                Ok(())
            }
            CipherMode::Cbc(iv_mode) => {
                if buf.len() < 16 || buf.len() % 16 != 0 {
                    bail!("CBC butuh kelipatan 16 byte");
                }
                let iv = self.iv_bytes(iv_sector, iv_mode);
                if encrypt {
                    let mut prev = iv;
                    for block in buf.chunks_exact_mut(16) {
                        let mut b = [0u8; 16];
                        for j in 0..16 {
                            b[j] = block[j] ^ prev[j];
                        }
                        self.data_cipher.encrypt_block(&mut b);
                        block.copy_from_slice(&b);
                        prev = b;
                    }
                } else {
                    let mut prev = iv;
                    for block in buf.chunks_exact_mut(16) {
                        let mut c = [0u8; 16];
                        c.copy_from_slice(block);
                        let mut p = c;
                        self.data_cipher.decrypt_block(&mut p);
                        for j in 0..16 {
                            p[j] ^= prev[j];
                        }
                        block.copy_from_slice(&p);
                        prev = c;
                    }
                }
                Ok(())
            }
        }
    }

    /// Dekripsi satu sektor (indeks relatif terhadap awal data payload).
    pub fn decrypt_sector(&self, sector: u64, buf: &mut [u8]) -> Result<()> {
        if buf.len() != self.sector_size {
            bail!("ukuran sektor tidak cocok");
        }
        self.crypt_one_sector(self.iv_tweak.wrapping_add(sector), buf, false)
    }

    /// Enkripsi satu sektor (untuk fixture/test).
    pub fn encrypt_sector(&self, sector: u64, buf: &mut [u8]) -> Result<()> {
        if buf.len() != self.sector_size {
            bail!("ukuran sektor tidak cocok");
        }
        self.crypt_one_sector(self.iv_tweak.wrapping_add(sector), buf, true)
    }

    /// Dekripsi/enzkripsi buffer yang sejajar sektor; `sector` = indeks sektor awal.
    pub fn crypt_buffer(&self, sector: u64, buf: &mut [u8], encrypt: bool) -> Result<()> {
        self.crypt_sectors_in_place(sector, buf, encrypt)
    }
}

impl std::fmt::Debug for CryptCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CryptCtx")
            .field("mode", &self.mode)
            .field("sector_size", &self.sector_size)
            .field("iv_tweak", &self.iv_tweak)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xts_roundtrip() {
        let key: Vec<u8> = (0..64).collect();
        let ctx = CryptCtx::new("aes-xts-plain64", &key, 512, 0).unwrap();
        let orig: Vec<u8> = (0..512).map(|i| (i * 7 % 251) as u8).collect();
        let mut buf = orig.clone();
        ctx.encrypt_sector(3, &mut buf).unwrap();
        assert_ne!(buf, orig);
        ctx.decrypt_sector(3, &mut buf).unwrap();
        assert_eq!(buf, orig);
        // sektor lain harus berbeda hasilnya
        let mut b2 = orig.clone();
        ctx.encrypt_sector(4, &mut b2).unwrap();
        assert_ne!(b2, buf);
    }

    #[test]
    fn cbc_essiv_roundtrip() {
        let key: Vec<u8> = (0..32).collect();
        let ctx = CryptCtx::new("aes-cbc-essiv:sha256", &key, 512, 0).unwrap();
        let orig: Vec<u8> = (0..512).map(|i| (i * 13 % 253) as u8).collect();
        let mut buf = orig.clone();
        ctx.encrypt_sector(1, &mut buf).unwrap();
        assert_ne!(buf, orig);
        ctx.decrypt_sector(1, &mut buf).unwrap();
        assert_eq!(buf, orig);
    }

    #[test]
    fn af_diffuse_is_deterministic() {
        let mut a = vec![1u8; 64];
        let mut b = vec![1u8; 64];
        af_diffuse("sha256", &mut a).unwrap();
        af_diffuse("sha256", &mut b).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, vec![1u8; 64]);
        // panjang 32 = 1 blok sha256, 40 = 1 blok + padding 8
        let mut c = vec![2u8; 40];
        af_diffuse("sha256", &mut c).unwrap();
        assert_eq!(c.len(), 40);
    }
}
