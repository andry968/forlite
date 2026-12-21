//! Test integrasi M3: LUKS1/LUKS2 sintetis (tanpa cryptsetup), unlock/index/
//! FTS/baca, triage CTF lintas source, dan report Markdown/HTML/JSON.
//!
//! Fixture LUKS dibangun murni dengan Rust memakai primitif `forcore::luks`
//! (header + keyslot AF-split + payload terenkripsi). Fixture ext4 memakai
//! `mkfs.ext4`/`debugfs` bila tersedia; kalau tidak ada, test dilewati.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use forcore::db::{Db, KIND_FILE};
use forcore::luks::CryptCtx;
use forcore::triage::{self, TriageOpts};
use forcore::{ops, report};
use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;

fn which(name: &str, extra: &[&str]) -> Option<PathBuf> {
    for c in std::iter::once(name).chain(extra.iter().copied()) {
        if let Ok(o) = Command::new(c).arg("--version").output() {
            if o.status.success() || !o.stderr.is_empty() {
                return Some(PathBuf::from(c));
            }
        }
    }
    None
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m3_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run(cmd: &mut Command) -> bool {
    match cmd.output() {
        Ok(o) => o.status.success(),
        Err(_) => false,
    }
}

fn mkfs_ext4() -> Option<PathBuf> {
    which("mkfs.ext4", &["/sbin/mkfs.ext4", "/usr/sbin/mkfs.ext4"])
}

fn debugfs() -> Option<PathBuf> {
    which("debugfs", &["/sbin/debugfs", "/usr/sbin/debugfs"])
}

/// Buat image ext4 berisi tree `src`; opsional hapus file via debugfs.
fn make_ext4(
    dir: &Path,
    name: &str,
    src: &Path,
    size_mb: usize,
    remove: Option<&str>,
) -> Option<PathBuf> {
    let mkfs = mkfs_ext4()?;
    let img = dir.join(name);
    {
        let f = File::create(&img).unwrap();
        f.set_len((size_mb * 1024 * 1024) as u64).unwrap();
    }
    let ok = run(Command::new(&mkfs)
        .arg("-q")
        .arg("-F")
        .arg("-t")
        .arg("ext4")
        .arg("-b")
        .arg("1024")
        .arg("-L")
        .arg("LUKSVOL")
        .arg("-d")
        .arg(src)
        .arg(&img));
    if !ok {
        return None;
    }
    if let Some(path) = remove {
        if let Some(dbg) = debugfs() {
            let _ = run(Command::new(dbg)
                .arg("-w")
                .arg("-R")
                .arg(format!("rm {path}"))
                .arg(&img));
        }
    }
    Some(img)
}

fn pbkdf2_sha256(pass: &[u8], salt: &[u8], iter: u32, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    pbkdf2_hmac::<Sha256>(pass, salt, iter, &mut out);
    out
}

fn put_cstr(buf: &mut [u8], s: &str) {
    let b = s.as_bytes();
    buf[..b.len()].copy_from_slice(b);
}

/// Balik dari af_merge: pilih blok acak deterministik untuk stripes-1 pertama,
/// lalu blok terakhir = acc XOR master_key.
fn af_split(mk: &[u8], stripes: u32, hash: &str, seed: u64) -> Vec<u8> {
    let ks = mk.len();
    let n = stripes as usize;
    let mut out = vec![0u8; ks * n];
    let mut x = seed | 1;
    for i in 0..n - 1 {
        for b in &mut out[i * ks..(i + 1) * ks] {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
    }
    let mut acc = vec![0u8; ks];
    for i in 0..n - 1 {
        for j in 0..ks {
            acc[j] ^= out[i * ks + j];
        }
        forcore::luks::af_diffuse(hash, &mut acc).unwrap();
    }
    for j in 0..ks {
        out[(n - 1) * ks + j] = acc[j] ^ mk[j];
    }
    let af_len = (ks * n).div_ceil(512) * 512;
    out.resize(af_len, 0);
    out
}

fn master_key() -> Vec<u8> {
    (0..64u8)
        .map(|i| i.wrapping_mul(7).wrapping_add(0x31))
        .collect()
}

fn encrypt_payload(payload: &[u8], mk: &[u8], sector_size: usize) -> Vec<u8> {
    let mut data = payload.to_vec();
    let ss = sector_size;
    let pad = (ss - data.len() % ss) % ss;
    data.resize(data.len() + pad, 0);
    let ctx = CryptCtx::new("aes-xts-plain64", mk, ss, 0).unwrap();
    for (i, chunk) in data.chunks_exact_mut(ss).enumerate() {
        ctx.encrypt_sector(i as u64, chunk).unwrap();
    }
    data
}

/// Buat container LUKS1 sintetis berisi payload (mis. image ext4).
fn make_luks1(dir: &Path, name: &str, payload: &[u8], passphrase: &str) -> PathBuf {
    let mk = master_key();
    let pass_bytes = passphrase.as_bytes();
    let mk_salt = [0x11u8; 32];
    let slot_salt = [0x22u8; 32];
    let iter = 1000u32;
    let payload_offset_sectors = 16u32;
    let keyslot_sector = 8u32;
    let stripes = 4u32;

    let mut hdr = vec![0u8; 592];
    hdr[..6].copy_from_slice(b"LUKS\xba\xbe");
    hdr[6..8].copy_from_slice(&1u16.to_be_bytes());
    put_cstr(&mut hdr[8..40], "aes");
    put_cstr(&mut hdr[40..72], "xts-plain64");
    put_cstr(&mut hdr[72..104], "sha256");
    hdr[104..108].copy_from_slice(&payload_offset_sectors.to_be_bytes());
    hdr[108..112].copy_from_slice(&(mk.len() as u32).to_be_bytes());
    let mk_digest = pbkdf2_sha256(&mk, &mk_salt, iter, 20);
    hdr[112..132].copy_from_slice(&mk_digest);
    hdr[132..164].copy_from_slice(&mk_salt);
    hdr[164..168].copy_from_slice(&iter.to_be_bytes());
    put_cstr(&mut hdr[168..208], "11111111-2222-3333-4444-555555555555");
    // keyslot 0
    let slot = &mut hdr[208..256];
    slot[0..4].copy_from_slice(&0x00AC_71F3u32.to_be_bytes());
    slot[4..8].copy_from_slice(&iter.to_be_bytes());
    slot[8..40].copy_from_slice(&slot_salt);
    slot[40..44].copy_from_slice(&keyslot_sector.to_be_bytes());
    slot[44..48].copy_from_slice(&stripes.to_be_bytes());

    let derived = pbkdf2_sha256(pass_bytes, &slot_salt, iter, mk.len());
    let mut ks = af_split(&mk, stripes, "sha256", 0x1234_5678);
    let kctx = CryptCtx::new("aes-xts-plain64", &derived, 512, 0).unwrap();
    for (i, chunk) in ks.chunks_exact_mut(512).enumerate() {
        kctx.encrypt_sector(i as u64, chunk).unwrap();
    }

    let data_offset = payload_offset_sectors as usize * 512;
    let enc = encrypt_payload(payload, &mk, 512);
    let mut container = vec![0u8; data_offset + enc.len()];
    container[..hdr.len()].copy_from_slice(&hdr);
    let ks_off = keyslot_sector as usize * 512;
    container[ks_off..ks_off + ks.len()].copy_from_slice(&ks);
    container[data_offset..].copy_from_slice(&enc);
    let path = dir.join(name);
    fs::write(&path, &container).unwrap();
    path
}

/// Buat container LUKS2 sintetis (PBKDF2, AES-XTS plain64, sector 512).
fn make_luks2(dir: &Path, name: &str, payload: &[u8], passphrase: &str) -> PathBuf {
    let mk = master_key();
    let pass_bytes = passphrase.as_bytes();
    let header_size = 16384u64;
    let area_offset = 32768u64;
    let data_offset = 65536u64;
    let iter = 1000u32;
    let stripes = 4u32;
    let kdf_salt = vec![0x33u8; 32];
    let digest_salt = vec![0x44u8; 32];

    let derived = pbkdf2_sha256(pass_bytes, &kdf_salt, iter, mk.len());
    let mut ks = af_split(&mk, stripes, "sha256", 0x8765_4321);
    let kctx = CryptCtx::new("aes-xts-plain64", &derived, 512, 0).unwrap();
    for (i, chunk) in ks.chunks_exact_mut(512).enumerate() {
        kctx.encrypt_sector(i as u64, chunk).unwrap();
    }
    let digest = pbkdf2_sha256(&mk, &digest_salt, iter, 32);
    let b64 = base64::engine::general_purpose::STANDARD;
    let json = serde_json::json!({
        "keyslots": {
            "0": {
                "type": "luks2",
                "key_size": mk.len(),
                "af": { "type": "luks1", "stripes": stripes, "hash": "sha256" },
                "area": {
                    "type": "raw",
                    "offset": area_offset.to_string(),
                    "size": "4096",
                    "encryption": "aes-xts-plain64",
                    "key_size": mk.len()
                },
                "kdf": {
                    "type": "pbkdf2",
                    "hash": "sha256",
                    "iterations": iter,
                    "salt": b64.encode(&kdf_salt)
                }
            }
        },
        "digests": {
            "0": {
                "type": "pbkdf2",
                "keyslots": ["0"],
                "hash": "sha256",
                "iterations": iter,
                "salt": b64.encode(&digest_salt),
                "digest": b64.encode(&digest)
            }
        },
        "segments": {
            "0": {
                "type": "crypt",
                "offset": data_offset.to_string(),
                "size": "dynamic",
                "encryption": "aes-xts-plain64",
                "sector_size": "512",
                "iv_tweak": "0"
            }
        }
    });
    let json_bytes = serde_json::to_vec(&json).unwrap();
    assert!(json_bytes.len() < header_size as usize - 4096);

    let mut head = vec![0u8; 4096];
    head[..6].copy_from_slice(b"LUKS\xba\xbe");
    head[6..8].copy_from_slice(&2u16.to_be_bytes());
    head[8..16].copy_from_slice(&header_size.to_be_bytes());
    put_cstr(&mut head[24..72], "LUKSTEST2");
    put_cstr(&mut head[168..208], "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    let header = vec![0u8; header_size as usize];
    let mut header_vec = header;
    header_vec[..4096].copy_from_slice(&head);
    header_vec[4096..4096 + json_bytes.len()].copy_from_slice(&json_bytes);

    let enc = encrypt_payload(payload, &mk, 512);
    let total = data_offset as usize + enc.len();
    let mut container = vec![0u8; total];
    container[..header_size as usize].copy_from_slice(&header_vec);
    container[area_offset as usize..area_offset as usize + ks.len()].copy_from_slice(&ks);
    container[data_offset as usize..].copy_from_slice(&enc);
    let path = dir.join(name);
    fs::write(&path, &container).unwrap();
    path
}

fn contains_subslice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn case_contains(case: &Path, needle: &[u8]) -> bool {
    let mut files = vec![case.to_path_buf()];
    let mut wal = case.as_os_str().to_os_string();
    wal.push("-wal");
    files.push(PathBuf::from(wal));
    for p in files {
        if let Ok(b) = fs::read(&p) {
            if contains_subslice(&b, needle) {
                return true;
            }
        }
    }
    false
}

#[test]
fn luks1_luks2_unlock_index_fts_read_no_secret_in_db() {
    let dir = tmpdir("luks");
    let src = dir.join("src");
    fs::create_dir_all(src.join("etc")).unwrap();
    fs::write(src.join("flag.txt"), b"flag{encrypted_flag_file}\n").unwrap();
    fs::write(src.join("notes.txt"), b"hello from inside encrypted fs\n").unwrap();
    fs::write(src.join("etc/ghost.txt"), b"flag{deleted_inside_luks}\n").unwrap();
    let Some(ext) = make_ext4(&dir, "payload.ext4", &src, 8, Some("/etc/ghost.txt")) else {
        eprintln!("skip: mkfs.ext4 tidak tersedia");
        return;
    };
    let payload = fs::read(&ext).unwrap();
    let pass = "s3cret-luks-passphrase-xyz";
    let luks1 = make_luks1(&dir, "luks1.img", &payload, pass);
    let luks2 = make_luks2(&dir, "luks2.img", &payload, pass);

    let case = dir.join("case.db");
    let vol1_id;
    let vol2_id;
    let unlocked2;
    {
        let mut db = Db::open(&case).unwrap();
        // Source 1: LUKS1 ditambah tanpa passphrase -> terkunci.
        let s1 = ops::add_source(&mut db, &luks1, &case).unwrap();
        assert!(
            s1.logs.iter().any(|l| l.contains("locked")),
            "{:?}",
            s1.logs
        );
        assert!(s1.unlocked.is_empty());
        let v1 = db.volumes(s1.source_id).unwrap().remove(0);
        assert_eq!(v1.fs_type, "luks");
        let meta = v1.luks_meta().expect("metadata LUKS tersimpan");
        assert_eq!(meta.version, 1);
        assert_eq!(meta.cipher, "aes");
        assert_eq!(meta.mode, "xts-plain64");
        assert_eq!(meta.sector_size, 512);
        assert_eq!(db.stats(v1.id).unwrap().total, 0);
        assert_eq!(db.fts_count(v1.id).unwrap(), 0);
        vol1_id = v1.id;

        // Passphrase salah ditolak dan tidak mengubah status.
        assert!(ops::unlock_volume(&mut db, v1.id, "salah-passphrase").is_err());
        assert_eq!(db.volume_by_id(v1.id).unwrap().unwrap().fs_type, "luks");

        // Source 2: LUKS2 langsung di-unlock saat add.
        let opts = ops::AddOpts {
            passphrase: Some(pass.to_string()),
        };
        let s2 = ops::add_source_opts(&mut db, &luks2, &case, &opts).unwrap();
        assert_eq!(s2.unlocked.len(), 1);
        let v2 = db.volumes(s2.source_id).unwrap().remove(0);
        assert_eq!(v2.fs_type, "ext");
        let meta2 = v2.luks_meta().expect("metadata LUKS2 tetap ada");
        assert_eq!(meta2.version, 2);
        assert_eq!(meta2.label.as_deref(), Some("LUKSTEST2"));
        vol2_id = v2.id;
        unlocked2 = s2.unlocked[0].1.clone();

        // Unlock LUKS1 via API volume unlock.
        let u1 = ops::unlock_volume(&mut db, v1.id, pass).unwrap();
        assert_eq!(u1.fs_type, "ext");
        assert_eq!(u1.label.as_deref(), Some("LUKSVOL"));
        assert!(u1.entries >= 3);
        let v1_after = db.volume_by_id(v1.id).unwrap().unwrap();
        assert_eq!(v1_after.fs_type, "ext");
        assert_eq!(v1_after.luks_meta().unwrap().version, 1);

        // Passphrase tidak boleh ada di DB/WAL.
        assert!(!case_contains(&case, pass.as_bytes()));

        // Kunci hanya di memori: collect_keys dari passphrase bisa membuka
        // volume LUKS1 maupun LUKS2 (walau volume LUKS2 sudah ter-index).
        let keys = ops::collect_keys(&db, Some(pass));
        assert!(keys.contains_key(&v1.id));
        assert!(keys.contains_key(&v2.id));
        assert!(ops::collect_keys(&db, Some("salah")).is_empty());

        for (vid, vmeta_ver) in [(vol1_id, 1u8), (vol2_id, 2u8)] {
            let src_rec = db
                .source_by_id(db.volume_by_id(vid).unwrap().unwrap().source_id)
                .unwrap()
                .unwrap();
            let vol = db.volume_by_id(vid).unwrap().unwrap();
            assert_eq!(vol.luks_meta().unwrap().version, vmeta_ver);

            let flag = db.find_path(vid, "/flag.txt").unwrap().expect("flag.txt");
            assert_eq!(flag.kind, KIND_FILE);
            let data = ops::read_node_head_key(&src_rec, &vol, &flag, 128, keys.get(&vid)).unwrap();
            assert_eq!(data, b"flag{encrypted_flag_file}\n");

            // Tanpa kunci -> error jelas.
            let err = ops::read_node_head_key(&src_rec, &vol, &flag, 128, None).unwrap_err();
            assert!(format!("{err:#}").contains("LUKS"));

            // File terhapus di dalam LUKS tetap terbaca.
            let ghost = db
                .find_path(vid, "/etc/ghost.txt")
                .unwrap()
                .expect("deleted file in ext4");
            assert!(ghost.deleted);
            let gdata =
                ops::read_node_head_key(&src_rec, &vol, &ghost, 128, keys.get(&vid)).unwrap();
            assert_eq!(gdata, b"flag{deleted_inside_luks}\n");

            // FTS5 atas teks terdekripsi.
            let hits = db
                .search_content(Some(vid), &forcore::db::fts_query("encrypted"), 10)
                .unwrap();
            assert!(hits.iter().any(|h| h.node.path == "/notes.txt"), "{hits:?}");
            let hits = db
                .search_content(
                    Some(vid),
                    &forcore::db::fts_query("encrypted_flag_file"),
                    10,
                )
                .unwrap();
            assert!(hits.iter().any(|h| h.node.path == "/flag.txt"));
        }
        let _ = unlocked2;
        assert!(!case_contains(&case, pass.as_bytes()));
    }
    // Setelah DB ditutup pun passphrase tidak ada di file case/WAL.
    assert!(!case_contains(&case, pass.as_bytes()));
    assert!(vol1_id != vol2_id);
}

#[test]
fn triage_cross_source_and_report() {
    let dir = tmpdir("triage");
    let src = dir.join("src");
    fs::create_dir_all(src.join("secret")).unwrap();
    fs::create_dir_all(src.join("old")).unwrap();
    fs::write(src.join("flag.txt"), b"flag{file_content_flag}\n").unwrap();
    fs::write(
        src.join("secret/password.txt"),
        b"nothing suspicious here\n",
    )
    .unwrap();
    fs::write(src.join("backup.tar.gz"), b"not really a tarball\n").unwrap();
    fs::write(src.join("old/ghost.txt"), b"flag{deleted_ext4_flag}\n").unwrap();
    fs::write(src.join("CTF{name_flag}.txt"), b"just a name\n").unwrap();
    fs::write(src.join("notes.txt"), b"ordinary notes text\n").unwrap();
    let Some(ext) = make_ext4(&dir, "plain.ext4", &src, 8, Some("/old/ghost.txt")) else {
        eprintln!("skip: mkfs.ext4 tidak tersedia");
        return;
    };

    // Raw disk tanpa filesystem dengan flag di byte mentah.
    let mut raw = vec![0u8; 64 * 1024];
    let raw_flag = b"flag{raw_byte_volume}";
    raw[1234..1234 + raw_flag.len()].copy_from_slice(raw_flag);
    let raw_path = dir.join("rawdisk.bin");
    fs::write(&raw_path, &raw).unwrap();

    // Payload LUKS berisi flag sendiri.
    let lsrc = dir.join("lukssrc");
    fs::create_dir_all(&lsrc).unwrap();
    fs::write(lsrc.join("inside.txt"), b"flag{inside_luks_payload}\n").unwrap();
    let Some(lext) = make_ext4(&dir, "luks_payload.ext4", &lsrc, 8, None) else {
        eprintln!("skip: mkfs.ext4 tidak tersedia");
        return;
    };
    let lpayload = fs::read(&lext).unwrap();
    let pass = "triage-luks-pass";
    let luks_img = make_luks2(&dir, "triage_luks.img", &lpayload, pass);
    let luks_locked_img = make_luks1(&dir, "triage_locked.img", &lpayload, pass);

    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let s_plain = ops::add_source(&mut db, &ext, &case).unwrap();
    let s_raw = ops::add_source(&mut db, &raw_path, &case).unwrap();
    let s_luks = ops::add_source_opts(
        &mut db,
        &luks_img,
        &case,
        &ops::AddOpts {
            passphrase: Some(pass.to_string()),
        },
    )
    .unwrap();
    // Source LUKS terkunci (tanpa passphrase) -> harus dilewati dengan catatan.
    let s_locked = ops::add_source(&mut db, &luks_locked_img, &case).unwrap();
    assert!(s_locked.logs.iter().any(|l| l.contains("locked")));

    let mut keys: HashMap<i64, std::sync::Arc<CryptCtx>> = HashMap::new();
    for (vid, ctx) in &s_luks.unlocked {
        keys.insert(*vid, ctx.clone());
    }
    let opts = TriageOpts {
        source_id: None,
        quick: false,
        passphrase: None,
        keys: keys.clone(),
        rules: None,
};
    let rep = triage::run(&db, &opts).unwrap();
    assert!(rep.stats.volumes_scanned >= 3);
    assert!(rep.stats.volumes_skipped >= 1, "LUKS terkunci dilewati");
    assert!(
        rep.notes.iter().any(|n| n.contains("LUKS locked")),
        "{:?}",
        rep.notes
    );

    let find_flag = |v: &str| {
        rep.flags.iter().find(|f| f.value == v).unwrap_or_else(|| {
            panic!(
                "flag {v} tidak ditemukan; flags={:?}",
                rep.flags.iter().map(|f| &f.value).collect::<Vec<_>>()
            )
        })
    };

    let f_content = find_flag("flag{file_content_flag}");
    assert_eq!(f_content.path.as_deref(), Some("/flag.txt"));
    assert!(f_content.node_id.is_some());
    assert!(!f_content.deleted);
    assert!(
        f_content.locations.iter().any(|l| l.kind == "content"),
        "harus ada lokasi content: {:?}",
        f_content.locations
    );
    assert!(
        f_content
            .locations
            .iter()
            .any(|l| l.kind == "raw" && l.offset.is_some()),
        "raw scan harus merge offset ke temuan yang sama: {:?}",
        f_content.locations
    );

    let f_deleted = find_flag("flag{deleted_ext4_flag}");
    assert_eq!(f_deleted.path.as_deref(), Some("/old/ghost.txt"));
    assert!(f_deleted.deleted);

    let f_name = find_flag("CTF{name_flag}");
    assert!(f_name
        .path
        .as_deref()
        .unwrap_or("")
        .contains("CTF{name_flag}"));
    assert!(f_name.locations.iter().any(|l| l.kind == "filename"));

    let f_luks = find_flag("flag{inside_luks_payload}");
    assert_eq!(f_luks.path.as_deref(), Some("/inside.txt"));
    assert!(f_luks.node_id.is_some());

    let f_raw = find_flag("flag{raw_byte_volume}");
    assert!(f_raw.path.is_none());
    assert_eq!(f_raw.offset, Some(1234));
    assert_eq!(f_raw.source_id, s_raw.source_id);

    // Nama mencurigakan.
    let susp_reason = |p: &str| {
        rep.suspicious
            .iter()
            .find(|n| n.path == p)
            .map(|n| n.reason.as_str())
    };
    assert_eq!(susp_reason("/secret/password.txt"), Some("password"));
    assert_eq!(susp_reason("/backup.tar.gz"), Some("archive"));
    assert_eq!(susp_reason("/flag.txt"), Some("flag"));

    // File terhapus masuk daftar.
    assert!(rep.deleted.iter().any(|d| d.path == "/old/ghost.txt"));

    // Quick mode: scan byte dilewati -> flag raw-only hilang, data scan 0.
    let quick_opts = TriageOpts {
        source_id: None,
        quick: true,
        passphrase: None,
        keys,
        rules: None,
};
    let qrep = triage::run(&db, &quick_opts).unwrap();
    assert_eq!(qrep.stats.bytes_raw_scanned, 0);
    assert!(!qrep
        .flags
        .iter()
        .any(|f| f.value == "flag{raw_byte_volume}"));
    assert!(qrep
        .flags
        .iter()
        .any(|f| f.value == "flag{file_content_flag}"));
    assert!(qrep.stats.elapsed_ms <= rep.stats.elapsed_ms + 1000);

    // Filter source.
    let only_raw = TriageOpts {
        source_id: Some(s_raw.source_id),
        quick: false,
        passphrase: None,
        keys: HashMap::new(),
        rules: None,
};
    let rrep = triage::run(&db, &only_raw).unwrap();
    assert!(rrep.flags.iter().all(|f| f.source_id == s_raw.source_id));
    assert!(rrep
        .flags
        .iter()
        .any(|f| f.value == "flag{raw_byte_volume}"));
    assert!(!rrep
        .flags
        .iter()
        .any(|f| f.value == "flag{file_content_flag}"));

    // Report build + semua format.
    let cr = report::build(&db, rep.clone(), &case).unwrap();
    assert_eq!(cr.totals.sources, 4);
    assert!(cr.totals.volumes >= 4);
    assert_eq!(cr.totals.flags, rep.flags.len());
    assert!(!cr.sources.is_empty());
    assert!(cr.timeline.dated_files > 0);

    let md = report::render_markdown(&cr);
    assert!(md.contains("# Forlite Case Report"));
    assert!(md.contains("flag{file_content_flag}"));
    assert!(md.contains("flag{raw_byte_volume}"));
    assert!(md.contains("## CTF Triage"));
    assert!(md.contains("LUKS"));
    assert!(md.contains("locked"));
    assert!(md.contains("Notes"));

    let html = report::render_html(&cr);
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("flag{file_content_flag}"));
    assert!(html.contains("CTF Triage"));
    assert!(html.contains("</html>"));

    let js = report::render_json(&cr).unwrap();
    let v: serde_json::Value = serde_json::from_str(&js).unwrap();
    assert_eq!(v["totals"]["sources"], 4);
    assert_eq!(v["totals"]["flags"], rep.flags.len() as u64);
    assert_eq!(v["triage"]["quick"], false);

    // Tag masuk report.
    let vol_plain = db.volumes(s_plain.source_id).unwrap().remove(0);
    let flag_node = db.find_path(vol_plain.id, "/flag.txt").unwrap().unwrap();
    db.add_tag(flag_node.id, "bukti-ctf").unwrap();
    let rep2 = triage::run(&db, &qrep_opts_quick(&rep)).unwrap();
    let cr2 = report::build(&db, rep2, &case).unwrap();
    assert_eq!(cr2.tags.len(), 1);
    assert_eq!(cr2.tags[0].label, "bukti-ctf");
    assert!(report::render_markdown(&cr2).contains("bukti-ctf"));
}

fn qrep_opts_quick(_rep: &triage::TriageReport) -> TriageOpts {
    TriageOpts {
        source_id: None,
        quick: true,
        passphrase: None,
        keys: HashMap::new(),
        rules: None,
}
}
