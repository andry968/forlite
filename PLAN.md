# PLAN — forlite (Autopsy legacy remake yang ringan)

Dokumen ini adalah peta tujuan akhir, keputusan desain, dan roadmap kerja.
`README.md` fokus ke fitur yang sudah jadi + cara pakai + angka benchmark;
file ini fokus ke **kenapa** dan **apa yang berikutnya** supaya agent/orang
lain bisa melanjutkan tanpa membaca riwayat percakapan.

## 1. Tujuan akhir

Membuat pengganti Autopsy legacy yang ringan dan cepat untuk investigasi
forensik/CTF:

- Buka image bukti dan **langsung lihat isinya** — tanpa JVM, tanpa Solr,
  tanpa langkah "Add Host" / wizard bertingkat.
- Satu binary kecil (Rust) untuk CLI, satu binary server lokal yang menyajikan
  UI browser (SPA tertanam), nanti dikemas jadi aplikasi desktop (Tauri).
- RAM rendah, startup instan, index cepat, pencarian lintas source dalam satu
  case. **Bukan** pengganti Autopsy untuk ingest enterprise berskala juta file
  dengan multi-user; fokus ke satu analis di mesin lokal.

### Non-goal (saat ini)

- Multi-user / kolaborasi server terpusat.
- Menyimpan atau menulis ke dalam evidence; semua evidence **read-only**.
- Konversi seluruh image ke raw sebagai langkah wajib (harus bisa baca
  format virtual langsung; cache raw hanya fallback terbatas untuk TSK).
- Meniru semua modul Autopsy (email parser, registry, browser history, dll.)
  sebelum inti baca/index/cari/triage/report solid.

## 2. Batasan dan keputusan yang sudah dikunci

1. **Bahasa**: Rust (bukan Python/C). Tool eksternal (TSK `fls`/`icat`) hanya
   fallback untuk filesystem yang belum punya reader native.
2. **UI**: browser di `127.0.0.1` dulu; desktop app Tauri belakangan setelah
   fitur inti matang.
3. **Model case**: satu case = satu file SQLite (`.db`, di luar folder
   evidence). Di dalamnya ada **banyak data source** (image) eksplisit, mirip
   Autopsy legacy. **Tidak ada** pengelompokan folder-sebagai-case (ditolak
   user). Satu source bisa punya beberapa volume (partisi/LVM/LUKS).
4. **Format**: raw/`.img`/`.dd`, E01, VMDK, VDI (diminta kuat), qcow2/VHDX
   bonus. Target ukuran image ~40–50 GB; **hindari salinan konversi
   whole-image**.
5. **Filesystem**: prioritas ext4/Linux dulu (LVM2, squashfs, cpio/initramfs);
   NTFS sekunder; FAT/XFS/Btrfs dikenali. Reader native ext2/3/4, squashfs,
   cpio; NTFS/FAT masih lewat TSK.
6. **Ringan**: SQLite mode WAL + FTS5 (bukan JVM/Solr). Release profile thin
   LTO + panic abort. Binary CLI & server ditargetkan tetap kecil (single
   digit MB).
7. **Read-only**: evidence tidak pernah diubah. DB/cache ditulis di luar
   evidence. Passphrase LUKS dan master key **tidak boleh** disimpan ke DB.
8. **Pencarian global**: nama, isi (FTS5), timeline, tag, triage, dan report
   harus lintas source dalam satu case supaya "flag ada di salah satu file"
   tetap ketemu.
9. **Keamanan server lokal**: bind `127.0.0.1` saja + token sesi untuk semua
   `/api/*` (cegah DNS-rebinding/halaman lain membaca evidence).
10. **Bahasa produk**: UI dan pesan/log CLI dalam bahasa Indonesia; kode dan
    komentar mengikuti gaya repo (komentar Indonesia singkat).
11. **Commit**: commit setelah tiap milestone selesai dan test lulus.

## 3. Arsitektur

```
crates/forcore/   library inti (tanpa UI)
  image.rs        Format + Image::read_at (raw native, VDI native, VMDK native;
                  format lain fallback TSK)
  vdi.rs/vmdk.rs  reader format virtual native
  cache.rs        materialisasi raw sparse (hanya untuk TSK non-raw)
  partition.rs    MBR + GPT -> daftar volume kandidat
  fsprobe.rs      deteksi fs/container pada View (ext, ntfs, fat, xfs, btrfs,
                  squashfs, cpio, luks, lvm2)
  view.rs         View: window linear / peta segmen LVM / (M3) dekripsi LUKS
  lvm.rs          parse metadata LVM2 single-PV -> segmen LV
  luks.rs         (M3) parse header LUKS1/LUKS2, unlock keyslot, dekripsi
                  AES-XTS/CBC-ESSIV, View terdekripsi
  ext4.rs         index + baca file ext2/3/4 native (termasuk file terhapus)
  squashfs.rs     index + baca squashfs 4.0 (gzip/zlib/xz/lz4/zstd)
  cpio.rs         index + baca cpio newc mentah/gzip/xz/zstd
  compress.rs     helper dekompresi bersama
  scan.rs         Aho-Corasick paralel di file image (raw grep)
  textindex.rs    ekstraksi teks file -> FTS5
  triage.rs       (M3) triage CTF lintas source: flag, nama mencurigakan,
                  file terhapus, raw logical scan termasuk LUKS/VDI/VMDK
  report.rs       (M3) ringkasan case -> Markdown/HTML/JSON
  db.rs           SQLite schema + query (source, volume, node, node_fts, tag,
                  meta)
  index.rs        indexer TSK fallback (fls) + opsi
  ops.rs          operasi tingkat tinggi bersama CLI/server (add_source,
                  unlock, baca node, buka view)
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + SPA tertanam via build.rs)
web/              React + Vite + TypeScript SPA
scripts/          generator fixture
```

### Pipeline `add`

```
Image::open
  -> partition::detect (MBR/GPT; kalau tidak ada = whole image)
  -> untuk tiap partisi: probe_view
       LVM2  -> logical_volumes() -> kandidat LV (segmen mapped)
       lainnya -> kandidat volume
  -> untuk tiap kandidat: probe_view (container/LV)
       LUKS  -> parse header; kalau passphrase diberikan: unlock -> View
                terdekripsi -> probe fs dalam -> simpan volume + luks_json
                (tanpa kunci/passphrase); index + FTS
                kalau tidak: simpan volume fs_type="luks" (terkunci)
       Ext/Squashfs/Cpio -> index native lewat View -> FTS5 teks
       Ntfs/Fat -> fallback TSK (raw atau raw sparse cache)
       unknown -> dicatat, tidak di-index
```

Semua reader filesystem membaca lewat `View::read_at`, sehingga partisi,
LVM, VDI/VMDK, dan LUKS cukup di-compose di lapisan View tanpa mengubah
reader fs.

## 4. Skema DB (SQLite WAL + FTS5)

- `meta(k, v)` — schema_version.
- `source` — path, format, size, added_at, state, error, work_path.
- `volume` — source_id, idx, offset, length, fs_type, label, uuid, name,
  map_json (segmen LVM), `luks_json` (M3: metadata header LUKS non-rahasia).
- `node` — volume_id, inode, parent_path, path, name, kind, size, mode,
  uid, gid, atime, mtime, ctime, crtime, deleted; index untuk list_dir,
  path, inode, mtime.
- `node_fts` — FTS5 (path, content), rowid = node.id; file teks <= 8 MB,
  head 256 KB, tanpa NUL, >= 90% printable.
- `tag` — node_id, label, created_at, UNIQUE(node_id, label).

Versi saat ini: **v4** (v3 = M2; v4 menambah `volume.luks_json`; migrasi
memakai `ensure_column` supaya case lama tetap terbuka).

## 5. Status milestone

### Selesai

- **M0** (`7e71637`) — CLI `forlite`: deteksi image, MBR/GPT, ext4 index via
  TSK `fls`, SQLite, raw grep Aho-Corasick. `forlite` bisa list/cat/find/grep.
- **M1** (`c5f10d8`) — reader native VDI & VMDK, cache raw sparse hanya untuk
  TSK non-raw, server axum + token, SPA React tertanam, API browse/content/
  search/grep/SSE.
- **M2** (`6f6a997`) — reader native ext4/squashfs/cpio + LVM2 lewat `View`,
  FTS5 isi file lintas source, timeline, tag, API + UI panel Timeline/Tags.
- **M3** — LUKS1/LUKS2 unlock (PBKDF2/Argon2, AES-XTS/CBC-ESSIV) dengan
  kunci hanya di memori, unlock/index/FTS/baca, triage CTF lintas source
  (flag/nama/file terhapus/scan byte logical), report Markdown/HTML/JSON,
  CLI + API + panel UI Triage/Report/unlock.

### Kriteria selesai M3 (terpenuhi)

Rencana rinci M3 ada di bagian 6. Selesai kalau:

- image LUKS1 & LUKS2 (PBKDF2 atau Argon2id; cipher AES-XTS, CBC-ESSIV) bisa
  di-unlock dengan passphrase, filesystem di dalamnya di-index, dicari
  (FTS5), dibaca (`cat`/preview), dan di-triage;
- passphrase/master key tidak tersimpan di DB; server menyimpan kunci hanya
  di memori (cache per volume), CLI menerima `--passphrase`/env;
- triage CTF menemukan flag di isi file, nama file, file terhapus, dan scan
  byte logical volume (termasuk di dalam VDI/VMDK/LVM/LUKS), plus daftar
  nama mencurigakan/file terhapus, lintas source;
- report bisa dibuat dalam format Markdown/HTML/JSON dari CLI dan web
  (`/api/report`), memuat ringkasan source/volume, statistik, flag &
  temuan triage, tag, rentang timeline;
- test otomatis untuk LUKS (fixture sintetis LUKS1/LUKS2 tanpa butuh
  cryptsetup), triage, dan report lulus; README/PLAN diperbarui; commit.

## 6. Desain M3

### 6.1 LUKS

- `fsprobe` sudah mengenali `LUKS\xba\xbe` (`FsKind::Luks`). `luks.rs`
  mem-parse header langsung dari `View` (tanpa membaca seluruh image).
- **LUKS1**: header big-endian 592 byte; keyslot aktif `0x00AC71F3`;
  passphrase -> PBKDF2-HMAC(hash header) -> derived key; area keyslot
  didekripsi dengan cipher/mode header (sector 512, IV mulai 0) -> AF_merge
  -> kandidat master key; verifikasi dengan PBKDF2-HMAC(hash, salt
  mk-digest, iter, 20 byte) == mk_digest.
- **LUKS2**: binary header 4096 + area JSON (offset 4096..hdr_size);
  keyslot tipe `luks2` dengan KDF `pbkdf2` atau `argon2i`/`argon2id`;
  area terenkripsi (`area.encryption`, `area.key_size`) didekripsi ->
  AF_merge -> verifikasi digest `pbkdf2` (salt, iterations, hash, digest
  base64). Segment `0` memberi `offset`, `size` (dynamic = sisa device),
  `encryption`, `sector_size`, `iv_tweak`.
- **Cipher**: `aes-xts-plain64`/`xts-plain`, `aes-cbc-essiv:sha256`,
  `aes-cbc-plain64`/`plain`; hash `sha1`/`sha256`/`sha512`. Cipher lain
  (serpent/twofish) -> error jelas.
- **View terdekripsi**: `View` mendapat field opsional `crypt: Option<Arc<CryptCtx>>`.
  `read_at` membaca ciphertext dari `img`/segmen lalu mendekripsi per
  sektor (fast path buffer sejajar sektor); offset IV = `iv_tweak + indeks
  sektor relatif terhadap awal data payload`.
- **DB**: `volume.luks_json` menyimpan metadata non-rahasia (versi, uuid,
  cipher, mode, key_size, sector_size, data_offset, data_length, iv_tweak).
  Master key/passphrase tidak pernah ditulis. Volume LUKS yang belum
  di-unlock disimpan `fs_type="luks"`; setelah unlock di-update ke fs dalam
  (ext/squashfs/cpio/...) dan di-index + FTS.
- **Kunci di memori**: CLI `--passphrase` / env `FORLITE_PASSPHRASE` menurunkan
  kunci tiap proses; server menyimpan `Arc<CryptCtx>` di
  `HashMap<volume_id, Arc<CryptCtx>>` (hilang saat server mati) dan punya
  `POST /api/unlock`. UI: kolom passphrase saat add + form unlock untuk
  source yang punya volume LUKS terkunci.
- **Kompatibilitas**: `view_for_volume` tetap untuk volume biasa;
  `ops::open_view_with_key` membangun view terdekripsi; `read_node_head_key`
  dipakai server/CLI untuk volume LUKS; `textindex` menerima `View` siap
  pakai (plain atau terdekripsi).

### 6.2 Triage CTF

- Fungsi `triage::run(db, opts)` lintas source (opsional filter source),
  mengembalikan `TriageReport` (JSON): daftar `findings` + `notes` +
  statistik (bytes/files scanned, elapsed_ms).
- **Flag di isi file**: untuk tiap volume yang bisa dibaca, buka reader
  native ext4/squashfs/cpio (atau `icat` untuk NTFS/FAT) dan baca file
  reguler (head hingga batas ukuran, default 8 MB); ekstrak token
  `prefix{body}` (identifier 2..24 karakter, body 4..128 karakter tanpa
  spasi/newline). Termasuk file terhapus (ext4) dan nama file itu sendiri.
  Severity tinggi; simpan path, node_id, deleted, offset relatif.
- **Flag di byte volume**: scan logical `View` (bukan file mentah
  container!) per chunk dengan overlap, sehingga menemukan flag di ruang
  tak terpakai/slack, raw disk tanpa fs, dan di dalam LUKS terdekripsi,
  VDI/VMDK, LVM. Dedupe dengan temuan per-file (path ditempel ke temuan
  yang sama); simpan offset logical.
- **Nama mencurigakan**: `flag`, `secret`, `password`/`passwd`,
  `credential`, `id_rsa`/`id_ed25519`/`.pem`/`.ssh`, history
  (`.bash_history`, `.zsh_history`), arsip (zip/tar/gz/7z/rar).
- **File terhapus**: daftar file terhapus (dibatasi) sebagai petunjuk.
- **Terbatas/aman**: volume LUKS terkunci dilewati dengan catatan
  (`notes`); `--quick`/`quick=true` melewati raw scan byte volume (hanya
  file/nama); batas jumlah temuan per kategori.
- CLI `forlite triage [--source id] [--quick] [--json]`;
  server `POST /api/triage`; UI panel **Triage** dengan seksi Flag dan
  Temuan lain, klik temuan membuka file di preview.

### 6.3 Report

- `report::build(db, triage, case_path)` mengumpulkan: waktu generate, path
  case, daftar source + volume (format, fs, label, offset, ukuran,
  statistik entry/file/dir/deleted/bytes, status LUKS), total, tag (label,
  path, source, deleted), rentang timeline (mtime paling awal/terakhir per
  case + jumlah file bertanggal), ringkasan triage/flag/temuan/catatan.
- Render: **Markdown** (default, tabel rapi + flag di blok kode), **HTML**
  mandiri (CSS inline, escape HTML, siap dicetak), **JSON** (data mentah).
- CLI `forlite report [--format md|json|html] [--out file] [--source id]
  [--quick]`; default cetak ke stdout. `--quick` hanya memengaruhi triage.
- Server `GET /api/report?format=md|html|json&quick=bool&source_id=id`
  (content-type sesuai format; JSON = data report). UI panel **Report**:
  pilih format, tombol Buat, preview HTML / unduh file via blob + token.

## 7. Roadmap setelah M3

### M4 — kedalaman forensik & format

- NTFS native (MFT, data runs, ADS, $UsnJrnl/$LogFile bila perlu) supaya
  tidak bergantung TSK dan bisa jalan di dalam VDI/VMDK/LUKS tanpa cache raw.
- FAT/exFAT native; E01 native (EWF), qcow2/VHDX native; VMDK compressed/
  streamOptimized, snapshot berantai.
- LVM multi-PV, thin pool/snapshot/RAID; LUKS2 dengan keyslot `reencrypt`
  atau token keyring tidak didukung (cukup passphrase).
- Parser arsip (zip/tar/gz) dan deteksi file polyglot/magic; carver ringan
  untuk file terhapus (jpg/png/pdf/zip) memakai scan yang sudah ada.
- Ekstraksi teks lebih kaya: UTF-16 (umum di Windows), file > 8 MB bertahap,
  OCR tidak (terlalu berat).

### M5 — UX & desktop

- Tauri wrapper memanggil/menyematkan server lokal + auto-shutdown.
- Manajemen case: buka/buat case, hapus source/volume, re-index.
- Saved filter/search, ekspor hasil, multi-tag, catatan analis.
- Progress bar indexing (saat ini sinkron di request; SSE event sudah ada).

### v2 (ditunda)

- Analisis memory dump (profil OS, strings terstruktur, proses) — user
  meminta ditunda ke v2.
- Timeline lanjutan (atime/ctime/crtime), korelasi multi-source, plugin.

## 8. Testing & fixture

- Unit test kecil di modul (`scan.rs`, `luks.rs`, `triage.rs`, dll.).
- Integrasi:
  - `crates/forcore/tests/m0_cli.rs`, `m1_virtual.rs` (M0/M1),
  - `crates/forcore/tests/m2_native.rs` — ext4/squashfs/cpio/LVM/FTS/
    timeline/tag; fixture dari `mkfs.ext4`, `debugfs`, `mksquashfs`, `cpio`;
    skip kalau tool tidak ada.
  - `crates/forcore/tests/m3.rs` — fixture LUKS1 & LUKS2 sintetis buatan
    Rust (header + keyslot + payload ext4 terenkripsi memakai primitif
    `forcore::luks`), unlock/index/FTS/baca/triage/report; plus triage
    lintas source dan report md/html/json. Tidak wajib cryptsetup.
- Verifikasi manual dengan image buatan `cryptsetup` (LUKS1 PBKDF2, LUKS2
  PBKDF2, LUKS2 Argon2id, payload ext4 dienkripsi Python `cryptography` XTS)
  dan UI lewat headless Chrome/CDP di `/tmp/fortest` (tidak masuk repo).
- Benchmark dicatat di README (ms, ukuran binary, jumlah entry).
- Sebelum commit: `cargo test --workspace --release`, build web
  (`cd web && npm run build`) sebelum build server, uji endpoint/UI, cek
  `git status`.

## 9. Konvensi kerja untuk agent berikutnya

1. Baca `PLAN.md` + `README.md` + file modul yang akan disentuh.
2. Pertahankan abstraksi `View` untuk semua pembacaan volume; jangan
   menambah konversi whole-image.
3. Jangan pernah menulis passphrase/master key ke DB, log, atau file case.
4. Pesan UI/log/perintah dalam bahasa Indonesia; komentar kode ringkas.
5. Perubahan schema DB harus aditif + `ensure_column`/migrasi agar case
   lama tetap terbuka.
6. Tool sistem yang tidak tersedia di lingkungan ini (cryptsetup, losetup,
   root/device-mapper, `/usr/bin/time`): jangan jadikan hard dependency test;
   pakai fixture sintetis atau optional-skip.
7. Setelah fitur selesai: jalankan semua test, build web + release, ukur
   angka, update README (fitur + benchmark + status) dan PLAN (status/
   roadmap), lalu commit dengan pesan `M3: ...`.
8. Untuk uji server/Chrome: pakai `setsid`, simpan PID (jangan
   `pkill -f` pola yang ada di command line sendiri), token
   `x-forlite-token`.

## 10. Langkah berikutnya (checklist M3)

- [x] `Cargo.toml` forcore: `aes`, `sha2`, `sha1`, `pbkdf2`, `argon2`,
      `base64`, `zeroize`.
- [x] `luks.rs`: parse LUKS1/LUKS2, unlock PBKDF2/Argon2, AES-XTS/CBC-ESSIV,
      AF_merge, `CryptCtx`, verifikasi fixture `cryptsetup`.
- [x] `view.rs`: dukungan `crypt` + subview + fast path sektor.
- [x] `db.rs`: schema v4 `volume.luks_json`, update volume, delete nodes.
- [x] `ops.rs`: `AddOpts`, LUKS di pipeline add, `unlock_volume`,
      `open_view_with_key`, `read_node_head_key`; `textindex` terima View.
- [x] `triage.rs` + `report.rs`.
- [x] CLI: global `--passphrase`, `unlock`, `triage`, `report`, `cat` LUKS.
- [x] Server: key cache, `/api/unlock`, `/api/triage`, `/api/report`,
      `/api/state` info LUKS, add dengan passphrase.
- [x] Web UI: panel Triage, panel Report, input passphrase / unlock LUKS.
- [x] Test `m3.rs`, benchmark, update README + PLAN, commit M3.
