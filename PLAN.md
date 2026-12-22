# PLAN — forlite (Autopsy legacy remake yang ringan)

Dokumen ini adalah peta tujuan akhir, keputusan desain, dan roadmap kerja.
`README.md` fokus ke fitur yang sudah jadi + cara pakai + angka benchmark;
file ini fokus ke **kenapa** dan **apa yang berikutnya** supaya agent/orang
lain bisa melanjutkan tanpa membaca riwayat percakapan.

## 1. Tujuan akhir

Membuat pengganti Autopsy legacy yang ringan dan cepat untuk investigasi
forensik/CTF:

- Setiap masuk aplikasi mulai dari halaman **Open case / New case** (case-first,
  referensi alur evtx_workbench): buat case dari nama + path evidence atau
  buka case tersimpan, lalu masuk workspace. **Tidak ada** langkah "Add Host" /
  wizard bertingkat.
- Buka image bukti dan **langsung lihat isinya** — tanpa JVM, tanpa Solr.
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
- SQLite viewer in-file (diputuskan keluar scope M7 karena kompleks; bisa
  dipertimbangkan lagi nanti kalau dibutuhkan).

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
   NTFS, FAT12/16/32, exFAT native; XFS/Btrfs baru dikenali. Reader native
   ext2/3/4, squashfs, cpio, NTFS, FAT, exFAT; TSK hanya fallback bila
   struktur tidak didukung.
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
12. **Entry case-first**: setiap masuk selalu ke halaman Open case / New case
    (bukan langsung workspace). New case = nama case + path evidence (+Browse),
    Open case = daftar case tersimpan dengan resume opt-in dan hapus case.
    Close case kembali ke landing. Referensi tata letak: `evtx_workbench`.
13. **Shell UI**: baris paling atas `Forlite · <nama case> · v<versi>`
    (versi dari `/api/state` / `CARGO_PKG_VERSION`, bukan hardcode).
    Baris kedua: navigasi teks rata kiri (tanpa background button)
    `Main | Overview | Timeline | Artifacts | Annotations | Triage | Report | Help`
    (`Artifacts` = `Email | Web | Deleted`; `Timeline` = `List | Cluster`;
    tab `Annotations` berisi sub-tab `Tags | Notes`; `Help` = `About |
    Shortcuts | Tools`), dan search bar rata kanan. **Grep tidak
    lagi jadi tab utama**: karena `Search` (indeks) dan `Grep` (scan byte
    mentah) beda fungsi, raw scan dipertahankan sebagai aksi sekunder "Raw
    scan" di search bar + CLI `forlite grep`. Toggle sidebar kiri
    menjadi handle `>` yang menonjol di tepi kanan-tengah sidebar (saat
    tersembunyi tersisa handle `<`).
14. **Search**: tiga mode saling eksklusif `File | Content | All` (radio,
    bukan checkbox lepas), default **File**; `All` = nama file + isi (FTS5),
    case-wide lintas source (sesuai keputusan user).
15. **Panel persisten**: klik entri di Timeline, Triage, Annotations (Tags/
    Notes), Report, hasil
    pencarian, atau hasil raw scan hanya membuka preview di panel kanan; panel
    kiri dan tab aktif **tidak berubah** (tidak redirect/reveal ke tree). Tree
    hanya berubah saat user berada di Main dan mengklik file/folder.
16. **Preview kaya**: metadata kanan dikelompokkan (identitas/tipe, waktu,
    hash). Tab preview: Text, Hex, Metadata, Strings, plus viewer kontekstual
    (Image, Archive, Document) yang muncul sesuai tipe file. **Tanpa NSRL** dan
    **tanpa SQLite viewer**.
17. **Overview**: tab di antara Main dan Timeline berisi ringkasan grafis case
    (6 KPI tile + timeline aktivitas hero + File types donut + Per volume bar
    chart + triage pill + daftar penting; tanpa histogram ukuran file). KPI
    Sources punya pilihan All sources / salah satu source untuk memfilter
    seluruh overview. Data dari `/api/overview` yang ringan dan di-cache;
    grafik SVG inline tanpa library chart berat; palet warna bervariasi dan
    cerah (bukan semua biru/pastel). Disetujui user.
18. **Urutan roadmap**: **M5–M11 selesai, lalu M12 (MCP server), M13 (Tauri desktop app), dan M14 (Desktop features & Shortcuts).** Urutan selanjutnya: M12 → M13 → M14.
    milestone dan tidak dijadwalkan.
19. **Context menu klik kanan custom**: menu dasar ada **Copy** dan **Select
    all**; select all **hanya berlaku di section tempat klik kanan** (scope
    terisolasi: info file, tree, Text, Hex, Metadata, Strings, tabel Timeline/
    Annotations (Tags/Notes), hasil search/raw scan) — tidak pernah menyeleksi seluruh
    halaman/lintas section. Timeline/Triage/Annotations/Tags/raw scan punya item **See in
    Main** (pindah ke Main dan reveal node di tree; raw scan hanya bila hit
    bisa dipetakan ke node). Di Main: file punya **Download file**, folder
    punya **Download folder**; tujuan dipilih lewat dialog tree folder
    interaktif di komputer host (server lokal menulis ke path yang dipilih,
    dengan konfirmasi overwrite).

## 3. Arsitektur

```
crates/forcore/   library inti (tanpa UI)
  image.rs        Format + Image::read_at (raw/VDI/VMDK/qcow2 native;
                  format lain fallback TSK)
  vdi.rs/vmdk.rs/qcow2.rs  reader format virtual native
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
  ntfs.rs         MFT, fixup USA, atribut, data runs, ADS, file terhapus
  fat.rs          FAT12/16/32, LFN, subdir, entri terhapus
  exfat.rs        exFAT, rantai FAT/kontigu, entri terhapus
  carve.rs        carver signature jpg/png/pdf/zip streaming via View + scan/
                  extract_at/export_at untuk preview UI (M11)
  cluster.rs      (M10) agregasi timeline per bucket waktu untuk /api/timeline/cluster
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
  cases.rs        registry case (direktori cases, daftar/buat/hapus, judul)
  inspect.rs      tipe/MIME, metadata format, strings, hash streaming (MD5/SHA-256)
  archive.rs      daftar/ekstrak entri arsip (zip/tar/tar.gz/gz/xz/zstd, guard)
  document.rs     parser OOXML dasar (docx/xlsx/pptx)
  overview.rs     (M8) agregasi statistik case untuk dashboard `/api/overview`
  forensics.rs    (M9) extension mismatch, deteksi enkripsi, interesting-file rules
  email.rs        (M9) parser EML/MBOX + daftar pesan lintas file
  web.rs          (M9) Chrome/Firefox History/Downloads/Bookmarks/Search
                  (DB dibaca via salinan temp + sidecar WAL/SHM)
  db.rs juga menyediakan query deleted_files (M10)
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + SPA tertanam via build.rs)
crates/formcp/    (rencana M12) binary MCP server lokal untuk AI agent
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

- `meta(k, v)` — schema_version; juga menyimpan `title` case,
  `case_note` (M9) dan `interesting_rules` (custom rules JSON, M9).
- `source` — path, format, size, added_at, state, error, work_path.
- `volume` — source_id, idx, offset, length, fs_type, label, uuid, name,
  map_json (segmen LVM), `luks_json` (M3: metadata header LUKS non-rahasia).
- `node` — volume_id, inode, parent_path, path, name, kind, size, mode,
  uid, gid, atime, mtime, ctime, crtime, deleted; index untuk list_dir,
  path, inode, mtime.
- `node_fts` — FTS5 (path, content), rowid = node.id; file teks <= 8 MB,
  head 256 KB, tanpa NUL, >= 90% printable.
- `tag` — node_id, label, created_at, UNIQUE(node_id, label).
- `hash_cache` (M5/v5) — node_id PRIMARY KEY, size, sha256, md5, computed_at.
- `note` (M9/v6) — id, node_id (FK cascade), body, created_at, updated_at;
  index `note_node(node_id)`.
- `artifact_cache` (M9/v6) — kind PRIMARY KEY, sig, data (JSON hasil scan
  email/web), created_at; di-clear saat source/volume berubah.

Versi saat ini: **v6** (v3 = M2; v4 menambah `volume.luks_json`; v5 = M6
menambah tabel `hash_cache`; v6 = M9 menambah tabel `note` dan
`artifact_cache`; migrasi memakai `ensure_column` supaya case lama tetap
terbuka).

Tambahan schema (aditif, case lama tetap terbuka; status implementasi):

- **M5 (registry case, di luar schema node; sudah diimplementasikan)**: direktori cases (default
  `~/.local/share/forlite/cases/`, bisa di-override `--cases-dir`), satu file
  `<id>.db` per case + judul case/`created_at` di tabel `meta` (atau sidecar
  kecil). Server bisa hidup tanpa case aktif; daftar case dibaca dari
  direktori ini.
- **M6 `hash_cache` (sudah diimplementasikan, schema v5)**: `node_id INTEGER PRIMARY KEY REFERENCES node(id) ON
  DELETE CASCADE, size INTEGER, sha256 TEXT, md5 TEXT, computed_at INTEGER` —
  hash dihitung lazy saat diminta, bukan saat indexing (file besar). NSRL
  tidak termasuk (diputuskan tidak dipakai).
- **M5 export/download**: tidak perlu tabel baru; endpoint menulis file/folder
  hasil ekspor dari `View` ke direktori host yang dipilih user; progres boleh
  memakai SSE yang sudah ada.
- **M8 Overview (sudah diimplementasikan)**: tidak perlu tabel baru —
  agregasi SQL + cache ringkas di memori yang di-invalidasi saat source/tag/
  unlock/triage/note/rules berubah. `note` dan `artifact_cache` ditambahkan
  di M9 (schema v6).

## 5. Status milestone

### Selesai

- **M0** (`7e71637`) — CLI `forlite`: deteksi image, MBR/GPT, ext4 index via
  TSK `fls`, SQLite, raw grep Aho-Corasick. `forlite` bisa list/cat/find/grep.
- **M1** (`c5f10d8`) — reader native VDI & VMDK, cache raw sparse hanya untuk
  TSK non-raw, server axum + token, SPA React tertanam, API browse/content/
  search/grep/SSE.
- **M2** (`6f6a997`) — reader native ext4/squashfs/cpio + LVM2 lewat `View`,
  FTS5 isi file lintas source, timeline, tag, API + UI panel Timeline/Tags
  (kini di Annotations > Tags).
- **M3** — LUKS1/LUKS2 unlock (PBKDF2/Argon2, AES-XTS/CBC-ESSIV) dengan
  kunci hanya di memori, unlock/index/FTS/baca, triage CTF lintas source
  (flag/nama/file terhapus/scan byte logical), report Markdown/HTML/JSON,
  CLI + API + panel UI Triage/Report/unlock.
- **M4 (sebagian)** — native NTFS/FAT/exFAT/qcow2, carver, UTF-16 FTS;
  sisa backlog format/forensik dicatat di bagian 7.
- **M5** — halaman landing Open/New case + case store (`cases.rs`, API
  `/api/cases`), topbar 2 baris, nav teks + Overview placeholder (diganti
  dashboard penuh di M8), search radio
  `File | Content | All`, Raw scan sebagai aksi sekunder, handle sidebar
  `>`/`<`, preview persisten di semua panel, context menu custom (Copy,
  Select all scoped, See in Main, Download file/folder dengan dialog folder
  host + konfirmasi overwrite), report interaktif dari JSON.
- **M6** — inspector node lengkap (atime/ctime/crtime, mode, uid/gid, inode,
  tipe/MIME), hash SHA-256 + MD5 lazy streaming dengan cache `hash_cache`
  (schema v5), panel kanan terkelompok, tab Metadata native (PNG/EXIF JPEG-
  TIFF/PDF/OOXML) + fallback `exiftool` opsional. Tanpa NSRL.
- **M7** — tab preview Text/Hex/Metadata/Strings + viewer kontekstual Image
  (PNG/JPEG/GIF/WebP/BMP/SVG aman), Archive (zip/tar/tar.gz/gz/xz/zstd,
  daftar + preview entri, guard anti zip-bomb), Document (PDF via embed
  browser, OOXML docx/xlsx/pptx dasar; legacy `.doc/.xls/.ppt` ditolak jelas).
  SQLite viewer sengaja tidak dibuat.
- **M8** — dashboard Overview (`/api/overview` + cache invalidasi, KPI,
  histogram SVG, distribusi ekstensi/ukuran, per-volume, daftar file/tag/
  triage/volume terkunci/catatan, klik membuka preview/tab), preview header
  tag chips + input tambah tag inline, metadata terkelompok 3 kolom, splitter
  horizontal meta ↔ tabs/body (drag/keyboard/double-click, persist
  `forlite.metaHeight`, clamp).
- **M9** — extension mismatch + deteksi enkripsi + interesting-file rules
  (modal Rules di Triage, custom rules di `meta`, opsional `FORLITE_RULES`),
  catatan analis per-node (schema v6 `note`, editor preview, search) + case
  note (`meta`), tab **Annotations** (`Tags | Notes`, case note di Notes),
  tab **Artifacts** (`Email | Web`);
  parser EML/MBOX + tab preview Email, parser Chrome/Firefox (History/
  Downloads/Bookmarks/Search) via salinan temp + WAL/SHM, cache
  `artifact_cache`; findings mismatch/encrypted/interesting/notes ikut
  Overview, Triage, dan report. Registry hive tetap backlog.
- **Test M5–M7** — `crates/forcore/tests/m5_m6_m7.rs` (8 test: case registry,
  export file/folder/overwrite/path traversal, tipe/MIME, metadata
  PNG/JPEG/PDF/OOXML, MD5/SHA-256 + `hash_cache`, strings ASCII/UTF-16,
  arsip zip/tar/gz/xz/zstd/tar.gz + guard, dokumen OOXML + legacy).
- **Test M8–M9** — `crates/forcore/tests/m9.rs` (11 test: overview/triage/
  forensics counts, mismatch/encryption/rules, note CRUD/search/cascade +
  artifact cache, EML/MBOX + scan case, Chrome/Firefox + scan case pada
  fixture exFAT sintetis, WAL sidecar recovery, cache hit paths, remove
  source (cascade + FTS + artifact cache, source lain & file asli aman),
  histogram bucket aktivitas (celah kosong dilewati, berhenti di aktivitas
  terakhir), filter overview satu source).
- **M10** — `Artifacts > Deleted` (baca `node.deleted=1`, filter teks/source,
  klik preview + context menu, tanpa carving/recovery; API
  `/api/artifacts/deleted`), `Timeline > List | Cluster` (SVG Event Cluster,
  agregasi SQL per bucket, hover tooltip, klik bucket drill ke List
  terfilter rentang, drag brush/reset; API `/api/timeline/cluster`), registry
  shortcut `web/src/shortcuts.ts` (Ctrl+1..8, Alt+1..x per tab, `/`, `?`,
  Esc, Ctrl+C scoped, Ctrl+O, Ctrl+B, Ctrl+A) dan tab ke-8 **Help**
  (`About | Shortcuts | Tools`; versi dari `/api/state`, menggantikan
  hardcode `v1.0` di brand). Tanpa perubahan schema.
- **M11** — carving signature native Rust untuk JPEG/PNG/PDF/ZIP lewat
  `View` (`carve::scan`, `extract_at`, `export_at`), daftar `Carved` di
  `Artifacts > Deleted` dengan badge `carved`, tombol `Carve` di toolbar
  (hanya bila ada volume yang bisa discan), preview metadata + gambar/PDF/teks
  on demand tanpa menulis file temp, export opsional ke folder host lewat
  dialog konfirmasi; endpoint `/api/artifacts/carved`, `/carved/info`,
  `/carved/raw`, `/carved/export`. Evidence tetap read-only, tanpa
  PhotoRec/binary eksternal.
- **Test M10–M11** — `crates/forcore/tests/m10.rs` (2 test: bucket cluster +
  filter source/range/merge >72 bucket; query deleted + filter + limit) dan
  `crates/forcore/tests/m11.rs` (1 test: scan/extract/export JPEG/PNG/PDF/ZIP
  dari fixture exFAT sintetis, overwrite guard, batas max_files, byte
  evidence tidak berubah).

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

## 6. Desain detail (M3–M11)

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

### 6.4 Desain M5 — case shell & perbaikan workspace

**Landing Open/New case (referensi `evtx_workbench`):**

- Server bisa start **tanpa case aktif**. `App` tidak lagi memegang satu `Db`
  tetap; ia memegang *case store* + `Option<active_case>` (db, case_path,
  keys LUKS di memori). Ganti/tutup case = drop db + kosongkan cache kunci.
- Tiga view landing: `home` (pilihan **New case** / **Open case** + tombol
  resume opsional dari localStorage), `new` (form nama case + path evidence +
  Browse; submit membuat case lalu langsung indexing seperti alur `add`),
  `open` (daftar case: judul, jumlah source/evidence, modified; klik buka;
  tombol delete case tanpa menghapus evidence). Close case -> landing.
- API: `GET /api/cases`, `POST /api/cases` (judul + path), `POST
  /api/cases/{id}/open`, `POST /api/cases/{id}/close`, `DELETE
  /api/cases/{id}`; endpoint case yang sudah ada (`/api/state`, `/sources`,
  `/tree`, ...) bekerja terhadap case aktif dan mengembalikan error jelas bila
  belum ada case. CLI `--case` tetap kompatibel (langsung memakai file itu).
- Tidak ada langkah Add Host; satu case bisa banyak source (model bagian 2).

**Shell & navigasi:**

- Baris 1 topbar: `[logo] Forlite · <nama case> · v1.0` (versi aplikasi).
- Baris 2: kiri nav teks polos (bukan tombol ber-background):
  `Main | Overview | Timeline | Artifacts | Annotations | Triage | Report`; kanan
  search bar. Overview sudah berupa dashboard penuh (M8) dan Artifacts
  ditambahkan di M9 (`Email | Web`).
- **Search vs Raw scan** (jawaban pertanyaan bloat): `Search` bekerja di data
  terindeks — `File` = tabel `node` (nama/path), `Content` = FTS5 teks file
  (<=8 MB, printable, head 256 KB), `All` = gabungan; cepat dan hanya file
  yang ada di tree. `Grep`/raw scan memindai **byte mentah seluruh volume**
  via Aho-Corasick paralel, termasuk slack, file terhapus, area tak terpakai,
  dan format biner yang tidak masuk FTS — lebih lambat tapi bernilai forensik.
  Fungsinya tidak diduplikasi; tab `Grep` dihapus dari nav, raw scan jadi aksi
  sekunder di search bar (mis. tombol/menu "Raw scan") dan tetap ada di CLI
  `forlite grep`.
- Toggle sidebar dipindah dari topbar ke handle `>` di tepi kanan-tengah
  sidebar kiri (menonjol keluar); saat sidebar tersembunyi handle `<` tetap di
  tepi kiri agar bisa dibuka. Shortcut Ctrl/Cmd+B tetap.
- Search bar: radio tunggal `File | Content | All`, default `File`; `File` =
  `/api/search` nama/path, `Content` = `/api/search-content` (FTS5), `All` =
  gabungan nama + isi (dedupe node); scope selalu lintas source dalam case.
- `panel` untuk Main/Timeline/Artifacts/Annotations/Triage/Report/Overview/raw scan dipisah
  dari `selected` + `previewOpen`. `openEntry` **tidak** lagi
  `setPanel("browse")` dan tidak set `revealId`; preview memuat node
  berdasarkan `volume_id` node itu (boleh beda dari source aktif) tanpa
  mengganti panel/tree.
- Timeline & Triage: klik baris -> preview kanan, daftar tetap di tempat.
- **Raw scan (Grep)**: bukan tab nav; dipicu sebagai aksi sekunder dari search
  bar atau CLI. Hasil tetap di panel center sebagai tabel flat full-width/
  full-height mirip Timeline (kolom Source, Offset, Pattern, Context) tanpa
  tombol Close results dan tanpa header per-source
  (`/home/.../evidence.img ... MB/s · N hits`); ringkasan scan cukup di
  toolbar, keluar dengan pindah tab/mode. Klik hit -> panel kanan menampilkan
  detail hit + hex ASCII di sekitar offset (endpoint slice raw byte).
- **Context menu klik kanan custom** (ganti menu browser di area aplikasi;
  input teks tetap mendukung cut/copy/paste):
  - Item dasar di semua section: **Copy** (menyalin teks terseleksi, atau
    value/baris target bila tidak ada seleksi) dan **Select all**.
  - **Select all scoped**: setiap section dibungkus scope sendiri (info file,
    tree Main, view Text, Hex, Metadata, Strings, tabel Timeline/Annotations/Triage,
    hasil search/raw scan, report). Select all hanya menyeleksi teks/baris di
    scope terakhir yang diklik kanan; Ctrl/Cmd+A juga diarahkan ke scope aktif
    tersebut, tidak pernah ke seluruh halaman. Info file hanya terpilih di
    scope info file; tree hanya di scope tree.
  - Item kontekstual baris **Timeline / Triage / Annotations / raw scan**: **See in
    Main** -> pindah ke tab Main, ganti source ke node, expand ancestor di
    tree dan scroll/reveal file + buka preview. Untuk raw scan hanya aktif bila
    hit bisa dipetakan ke node (mis. berada di dalam rentang file); selain itu
    disabled dengan tooltip.
  - Item kontekstual **Main tree**: file -> **Download file**; folder ->
    **Download folder** (rekursif, hanya node allocated/readable, tanpa
    symlink; path relatif dipertahankan). Juga Copy path.
  - **Dialog tujuan download** (`Save to…`): modal tree browser folder host
    interaktif memakai `/api/browse` yang sudah ada (Home/Root/shortcuts,
    navigasi folder, bisa buat folder baru) + penanda folder writable; user
    pilih folder tujuan, konfirmasi nama/overwrite. Server menulis hasil
    ekspor lewat endpoint baru (mis. `POST /api/export`) streaming dari
    `View` ke direktori tujuan (file) atau membuat subfolder untuk folder;
    ada progress via SSE untuk ekspor besar. Tidak menulis ke evidence.
    (Ekspor hasil/zip archive massal tetap bisa menyusul di Mx.)
- Report: data report diambil sebagai JSON dan dirender interaktif di React
  (bagian source/volume, tag, flag/temuan triage, timeline) sehingga item yang
  bisa dibuka (path/node) bisa diklik -> preview kanan. Tombol generate +
  unduh format Markdown/HTML/JSON tetap ada.
- Annotations (Tags) / Search: klik hasil -> preview kanan, panel tetap (konsisten dengan
  timeline/triage/raw scan).

**File yang disentuh (perkiraan):** `web/src/App.tsx` (pecah komponen bila
perlu), `web/src/styles.css`, `crates/forserver/src/main.rs` (case store/API),
`crates/forcore/src/db.rs` (meta case), test server baru.

### 6.5 Desain M6 — file inspector: metadata, waktu, hash

- **Data node lengkap**: `/api/content` (atau `/api/fileinfo` baru)
  mengembalikan `atime`, `mtime`, `ctime`, `crtime` (kolom sudah ada di tabel
  `node`), `mode`, `uid`, `gid`, `size`, `inode`, `deleted`.
- **Tipe/MIME**: deteksi dari magic bytes + ekstensi (tabel signature internal
  untuk gambar, arsip, PDF, OOXML/OLE, SQLite, ELF, PE, teks, dll.; tidak
  wajib libmagic eksternal). Simpan `file_type` + `mime` di respons inspector.
- **Hash lazy**: SHA-256 + MD5 dihitung streaming lewat `View` saat user
  membuka preview (satu pass), dengan indikator progress/cancel; hasil disimpan
  di `hash_cache` (`node_id, size, sha256, md5, computed_at`) agar klik ulang
  instan. File sangat besar tidak memblokir UI (endpoint async/stream atau
  batas + tombol "compute"); hash tidak dihitung saat indexing.
- **NSRL tidak dipakai** (keputusan user): tidak ada import index, lookup,
  atau kolom NSRL di UI/DB.
- **Metadata tab (ala exiftool)**: parser native untuk EXIF JPEG/TIFF, chunk
  PNG, info PDF, properti OOXML (docx/xlsx/pptx), signature umum; fallback ke
  binary `exiftool` sistem **bila terpasang** (opsional, tidak dibundel).
  Tampilan key-value + raw JSON/copy.
- **Panel kanan Main (dikelompokkan):**
  1. *Identitas/tipe*: Type, MIME, Size, Mode, Status (allocated/deleted),
     Inode, Owner UID:GID.
  2. *Waktu* (berdekatan): Created (crtime), Accessed (atime), Modified
     (mtime), Changed (ctime); `—` bila filesystem tidak menyediakan.
  3. *Hash*: SHA-256, MD5 (dengan tombol copy/loading; tanpa NSRL).
- API: `/api/fileinfo?volume_id=&path=` (metadata + tipe/MIME), `/api/hash`
  (atau flag include_hash); schema `hash_cache` aditif +
  `ensure_column`/migrasi.
- **Keterbatasan yang diterima**: filesystem tanpa timestamp (mis. FAT untuk
  created/accessed) tampil `—`; hash file raksasa butuh waktu; exiftool hanya
  memperkaya format yang tidak diparse native.

### 6.6 Desain M7 — viewer tambahan di preview

Tab preview menjadi: `Text | Hex | Metadata | Strings` + tab kontekstual
`Image | Archive | Document`. Tab kontekstual hanya tampil bila tipe
file cocok (deteksi M6); default tetap Text/Hex, viewer lain dibuka saat tab
diklik. **SQLite viewer tidak dikerjakan** (keputusan user: dilewati karena
kompleks).

- **Strings**: endpoint `/api/strings` mengekstrak string printable ASCII dan
  UTF-16LE/BE (min length 4/6/8, offset, batas jumlah/byte, streaming); UI
  menampilkan tabel offset + teks + filter/search; tersedia untuk file biner
  atau teks.
- **Image viewer**: PNG/JPEG/GIF/WebP/BMP (TIFF bila didukung browser), zoom
  fit/100%, info dimensi; SVG dirender sebagai `<img>` (tidak inline agar
  script tidak jalan); endpoint `/api/raw` mengalirkan byte dengan
  `Content-Type` + dukungan Range, batas ukuran/decode.
- **Archive viewer**: daftar isi zip, tar, tar.gz/tgz, gz (single-member),
  xz/zstd; kolom nama, ukuran, compressed, mtime; klik entri -> preview isi
  (text/hex/image) lewat endpoint entry, tanpa menulis ke evidence; batas
  kedalaman nested, jumlah entri, ukuran ekstraksi (anti zip-bomb); zip
  terenkripsi dan 7z/rar -> pesan tidak didukung dulu (bisa fallback 7z
  eksternal nanti). Catatan: docx/xlsx adalah zip tetapi diarahkan ke
  Document viewer.
- **Document viewer**: PDF via `pdf.js` yang di-lazy-load sebagai chunk Vite
  terpisah (atau fallback embed browser); OOXML: docx -> teks terformat +
  gambar dasar, xlsx -> tab sheet + tabel read-only (batas sel), pptx ->
  slide teks dasar; `.doc/.xls/.ppt` legacy tidak didukung di awal. Batas
  ukuran file dan sel agar UI tidak hang.
- **Guardrail umum**: semua viewer read-only, batas ukuran/entri/waktu, error
  jelas untuk format tak didukung; preview tidak pernah menulis ke evidence.

### 6.7 Desain M8 — Overview dashboard (selesai, di-redesign pasca-M9)

Tab **Overview** di antara Main dan Timeline; data dari `GET /api/overview`
(dihitung dari DB, di-cache per case sampai ada perubahan source/tag/unlock/
triage/note/rules/remove). Layout penuh dengan kartu + grafik SVG inline
(tanpa dependency chart berat):

- **6 KPI tile**: Sources, Volumes, Entries, Files, Deleted, Size
  (Tags/Notes/Flags dihapus karena kartu/daftar di bawah sudah menuju ke
  sana). Di atas baris KPI (kanan atas) ada tombol gear yang membuka overlay
  ke bawah berisi pilihan All sources / satu source dengan tombol OK dan
  Cancel; klik di luar overlay atau Escape = Cancel. Pilihan baru diterapkan
  saat OK lewat `GET /api/overview?source_id=` untuk seluruh statistik.
- **Activity timeline hero**: grafik lebar penuh; bucket jam/hari/minggu
  diselaraskan dari mtime pertama, hanya bucket berisi file yang dikembalikan
  (celah kosong dilewati, digabung bila >72 bucket aktif), bucket terakhir
  berhenti tepat di aktivitas terakhir (tidak sampai "sekarang"); stacked
  allocated (teal) vs deleted (rose); label sumbu berubah sesuai skala
  (jam atau tanggal aktual); scroll horizontal bila padat.
- **File types** (kartu sendiri): di overview utama hanya donut (tanpa
  legend/scroll) dengan tombol ikon jendela di header yang membuka modal
  berisi donut besar, legend lengkap tanpa scroll, dan penjelasan (top 8
  ekstensi + `other`, tanpa ekstensi = `(none)`). Histogram ukuran file
  dihapus dari UI.
- **Per volume**: histogram vertikal bergaya timeline (bar stacked
  allocated teal vs deleted rose, sumbu jumlah file, label volume/FS +
  jumlah files/deleted + ukuran per kolom).
- **Tinggi kartu**: File types, Per volume, dan Largest files memakai tinggi
  yang sama (grid 3 kolom di layar lebar, 2/1 kolom di layar kecil); donut
  dan histogram memanjang mengisi tinggi kartu, daftar Largest files scroll
  di dalam kartu.
- **Triage summary**: pill/chip berwarna cerah per kategori (flags,
  suspicious, deleted, mismatch, encrypted, interesting) + catatan singkat.
- **Daftar penting (clickable)**: file terbesar top 10, file terbaru
  (modified), tags (label + terbaru), analyst notes.
- **Banner kondisional**: indexing berjalan, volume LUKS terkunci, source
  error — hanya muncul saat relevan (bukan kartu terpisah).
- **Palet**: CSS variable cerah `--chart-1..7`, `--chart-alloc` (teal 500),
  `--chart-del` (rose 500) — bervariasi, tidak biru monoton dan tidak pastel.
- **Interaksi**: klik KPI/kartu/daftar mengarah ke tab terkait (Timeline/
  Triage/Annotations) atau membuka preview kanan tanpa kehilangan tab; empty
  state jelas (belum ada source / semua volume terkunci / indexing).
- **Performa**: agregasi SQL (`GROUP BY` ekstensi dari nama file, bucket
  mtime, ukuran) + index tambahan bila perlu; cache hasil; hindari query per
  node di endpoint.

### 6.8 Desain M8 — tambahan preview inspector (selesai)

Tambahan UX untuk panel preview kanan; tidak mengubah evidence/DB, hanya
komponen preview + CSS + localStorage.

- **Tag di kepala preview**: pindahkan chip tag + input tambah tag dari baris
  terpisah di bawah metadata ke `.pv-head`, di samping judul file. Nama file
  tetap prioritas (ellipsis + tooltip); klaster tag boleh wrap ke baris kedua
  di dalam head atau diringkas `+N` saat preview sempit. Input `+ tag` dibuat
  ringkas (tombol inline yang membuka input kecil); Enter menambah, Esc
  menutup. Hapus `.tags-row` terpisah. API/DB tag tidak berubah.
- **Metadata grouped lebih padat**:
  - Grup *Identity/type* memakai grid 3 kolom mendatar:
    `Type | MIME | Size`, lalu `Mode | Status | Inode`, lalu `Owner` dengan
    `grid-column: 1 / -1` (setara `1 / 4` / `span 3` pada grid 3 kolom) supaya
    tidak ada sel kosong yang terlihat; grid tanpa border sel sehingga tidak
    terasa "bolong". Kolom MIME boleh lebih lebar (rasio kolom/minmax) dan
    nilai panjang ellipsis + tooltip.
  - Grup *Time* tetap 2×2 (4 timestamp butuh lebar); *Hash* tetap full-width
    per baris + Copy (SHA-256/MD5 tidak dipotong 3 kolom).
  - Rapikan padding/gap antar grup dan header grup; jangan menambah field hanya
    untuk mengisi ruang. Konten tambahan hanya jika forensik berguna (mis. info
    volume/fs atau badge extension mismatch dari M9).
- **Splitter horizontal meta ↔ tab+body**:
  - Pisahkan `.pv-main` (tabs + `.pv-body`) dari `.pv-meta.grouped`; pasang
    divider horizontal di antaranya (`role="separator"`, `aria-orientation`
    horizontal, drag pointer mengubah tinggi meta, cursor `row-resize`, hit
    area ~6–8px, hairline `--line`).
  - Tinggi meta default auto (fit konten, cap persentase tinggi preview);
    setelah drag menjadi px tetap dan persist di localStorage
    `forlite.metaHeight`; double-click reset ke auto; keyboard ArrowUp/Down
    ±16px (Shift ±64px).
  - Batas: meta min ~72px (dapat diciutkan bila perlu), area tabs+body min
    ~140px; clamp saat preview/window resize dan pada mode overlay. Meta dan
    body scroll sendiri-sendiri.

### 6.9 Desain M9 — lightweight forensic modules (selesai)

Catatan implementasi: tabel `note` + `artifact_cache` (schema v6), meta
`case_note` + `interesting_rules`, endpoint `/api/notes`, `/api/case-note`,
`/api/rules`, `/api/artifacts/email`, `/api/artifacts/email/messages`,
`/api/artifacts/web`; modul `forensics.rs`, `email.rs`, `web.rs`; UI tab
**Annotations** (`Tags | Notes`), tab Artifacts, modal Rules, tab preview
Email. Registry hive tetap kandidat backlog (tidak dikerjakan di M9).

Revisi pasca-implementasi (keputusan user): tab `Tags` diganti menjadi
`Annotations` dengan sub-tab `Tags | Notes` (konsisten dengan `Artifacts >
Email | Web`). `Notes` berisi daftar catatan lintas file (urut `updated_at`,
search `?q=`, klik baris membuka preview, hapus, konteks menu) dan editor
**case note**. Sidebar dock `ANALYSIS`/`NOTES` yang sempat dibuat akhirnya
**dihapus** karena menduplikasi isi `Annotations > Notes`; sidebar kiri kini
hanya berisi SOURCES (tinggi penuh) + footer Close case, dan shortcut artefak
cukup lewat nav **Artifacts**. Overview KPI Tags/Notes dan daftar catatan
melakukan deep-link ke sub-tab terkait; sub-tab terakhir dipersist di
`localStorage` (`forlite.annKind`). Tidak ada perubahan schema/backend.

Fokus ke modul Autopsy ringan yang memakai ulang `View`/index/hasil yang ada;
tanpa JVM/Solr/NSRL, evidence tetap read-only.

- **Extension mismatch detector**: bandingkan ekstensi vs `file_type`/MIME hasil
  `inspect.rs`; whitelist tipe ambigu (text/plain, `.bin`, tanpa ekstensi,
  Office macro, arsip) untuk menekan false positive. Dihitung on-demand (tanpa
  schema), tampil sebagai badge di preview dan daftar di Overview/Triage/
  report.
- **Encryption detection**: deteksi ringan file/container terenkripsi (ZIP
  encrypted flag, PDF `/Encrypt`, OLE/Office terenkripsi, header
  VeraCrypt/TrueCrypt; LUKS sudah ada) — hanya label/temuan, tanpa cracking.
- **Analyst notes**: tabel aditif `note(id, node_id, body, created_at,
  updated_at)` dengan cascade hapus node (schema v6); editor kecil di preview;
  tampil di report/Overview dan bisa dicari.
- **Interesting-file rules**: daftar rules internal + file konfigurasi opsional
  (ekstensi/nama/path pattern); hasil digabung sebagai temuan triage dengan
  alasan jelas dan batas jumlah.
- **Email artifacts (EML/MBOX + list)**: parser native header + multipart
  teks/html + lampiran via buffer berbatas; **daftar pesan lintas file** di
  tab `Artifacts > Email` (Date, From, To, Subject, Attachments, Source/Path;
  klik baris -> detail di preview), bukan hanya tab kontekstual per-file.
  Lampiran bisa dibuka viewer/Hex/Text yang ada atau diekspor lewat dialog
  tulis yang ada. MBOX diiterasi per pesan dengan limit; hasil parse di-cache
  di tabel aditif. PST/OST tidak didukung (pesan jelas).
- **Web artifacts (Chrome/Chromium + Firefox dulu)**: parser khusus
  SQLite/JSON browser, bukan SQLite viewer generik — `History` (URL, title,
  visit time, host), `Downloads` (URL, target path, ukuran, status, waktu),
  `Bookmarks` (judul, URL, folder), `Search` (query pencarian bila ada di DB
  history). Tampil sebagai `Artifacts > Web` dengan sub-tab
  `History | Downloads | Bookmarks | Search` (kolom host hasil ekstraksi URL;
  IP literal dari URL bisa ditandai; IP tujuan sebenarnya tidak tersimpan
  andal di DB history -> network artifacts/PCAP ditunda). DB browser dibaca
  read-only lewat salinan memori/temp termasuk sidecar WAL/SHM; schema tak
  dikenal/corrupt -> lewati dengan catatan; batasi baris/ukuran. Cookies
  (domain/nama/expiry; nilai terenkripsi tidak didekripsi) opsional di
  backlog (tidak dijadwalkan).
- **Katalog artefak (adopsi konsep `Results` Autopsy)**: tab `Artifacts`
  menampilkan kategori + count (mirip Extracted Content / Keyword Hits) tapi
  hanya modul ringan yang dihitung on-demand dan di-cache. Tier M9: Email,
  Web (History/Downloads/Bookmarks/Search), Extension mismatch, Encryption,
  Interesting files, Notes. Tier lanjutan (backlog non-milestone): registry
  (OS info, user accounts, installed programs, USB devices, recent
  documents), entity & keyword hits (IP/email/phone/URL, literal/regex keyword
  list, custom keyword list), cookies metadata. EXIF metadata tetap per-file
  di tab Metadata preview (pvbody), bukan daftar agregat. Tidak diadopsi:
  call logs/contacts/SMS mobile, NSRL/hashset hits, SQLite viewer generik.
- **Kandidat lanjutan (opsional, tidak dijadwalkan)**: parser registry hive
  Windows dasar (`SYSTEM`/`SOFTWARE`/`NTUSER.DAT`: Run keys, installed apps,
  USB, user accounts, recent documents), network artifacts (PCAP/DNS
  cache/hosts), thumbnail/gallery gambar. Jangan jadi milestone terpisah
  kecuali kebutuhan nyata muncul.
- **Penempatan UI (nav menjadi `Main | Overview | Timeline | Artifacts |
  Annotations | Triage | Report`; revisi: `Annotations` = `Tags | Notes`)**:
  - **Preview kanan**: badge kecil di header untuk mismatch/encrypted/ada
    catatan; field status mismatch/encryption di metadata; editor catatan
    per-file di inspector (group `Notes` atau tombol di header); tab
    kontekstual `Email` (EML/MBOX) dan `Registry` (hive) sejajar
    Image/Archive/Document.
  - **Artifacts (tab navigasi baru, satu pintu)**: sub-tab `Email | Web`
    (nanti `Registry`), masing-masing daftar penuh full-width/full-height
    seperti Timeline; `Web` punya segmen `History | Downloads | Bookmarks |
    Search`; filter/urut/waktu + klik baris membuka detail/preview tanpa
    kehilangan daftar. Satu top-level tab dipilih supaya nav tidak bengkak;
    kategori + count ditampilkan seperti katalog `Results` Autopsy.
  - **Sidebar kiri bawah**: dock `ANALYSIS`/`NOTES` awalnya direncanakan
    (daftar catatan, case note, shortcut artefak) tetapi **dihapus** setelah
    evaluasi UI karena menduplikasi `Annotations > Notes`; SOURCES memakai
    tinggi penuh dan shortcut artefak lewat nav `Artifacts`.
  - **Triage**: section/filter baru `Extension mismatch`, `Encrypted`,
    `Interesting files` (plus temuan registry/browser bila dibuat); pengaturan
    rules interesting-file lewat modal di toolbar Triage, tetap satu panel.
  - **Overview**: KPI + daftar clickable mismatch/encrypted/catatan menuju
    preview atau Triage terfilter; ringkasan jumlah email/web artifacts.
  - **Annotations** (revisi dari rencana awal `Tags` murni): sub-tab
    `Tags | Notes`. `Tags` tetap daftar label; `Notes` daftar catatan lintas
    file + search + editor case note.
  - **Report**: section temuan baru (mismatch, encrypted, interesting files,
    catatan analis); ringkasan email/web artifacts bila ada.
  - **Main**: bila gallery dibuat, cukup toggle `List | Gallery` di toolbar tree,
    bukan tab baru.
  - **Nav 7 item**: masih wajar, tapi jaga tetap satu baris dengan search di
    kanan; di layar sempit izinkan wrap/scroll horizontal tanpa mengecilkan
    teks di bawah 12px. Tidak perlu menu/tab `Other`, `About`, atau `Credits`.

### 6.10 Desain M10 — Deleted artifacts, Timeline Cluster, shortcut, Help (selesai)

- **`Artifacts > Deleted`**: query `node.deleted=1` (kind file) lewat
  `db::deleted_files(source_id, q, limit)` — urut mtime terbaru, filter LIKE
  pada path/nama, clamp limit 1..5000. API `GET /api/artifacts/deleted`
  (`?q=&source_id=&limit=`) mengembalikan `{total, files}` dengan node + volume/
  source/fs/label. UI: sub-tab ketiga di Artifacts (`Email | Web | Deleted`),
  input filter teks, select source, tabel full-width, klik baris membuka
  preview node biasa, context menu (Copy, Select all, See in Main).
- **`Timeline > List | Cluster`**: modul `cluster.rs` mengelompokkan node
  bertanggal ke bucket waktu (default otomatis hour/day/week; bucket aktif
  saja, maksimal 72 bucket dengan merge bertetangga) + validasi source.
  `GET /api/timeline/cluster` (`?source_id=&from=&to=&bucket_secs=`) -> `{from,
  to, min, max, bucket_secs, dated_files, buckets:[{start,end,allocated,deleted,
  total}]}`. UI Cluster memakai SVG inline: bar stacked allocated/deleted,
  hover tooltip, klik bucket drill ke List dengan rentang `from..to`
  (`deleted=true`, chip rentang + Clear), drag brush untuk memilih rentang +
  tombol Drill selection/Reset. List tidak berubah.
- **Shortcut registry**: `web/src/shortcuts.ts` berisi daftar `SHORTCUTS`
  (grup Navigation/Search/Panel/Dialog-Overlay), `SHORTCUT_GROUPS`, dan
  catatan platform. Handler global di `App.tsx`: Ctrl+1..8 top tab
  (`Main..Help`), Alt+1..x sub-tab aktif (Timeline 1/2, Artifacts 1/2/3,
  Annotations 1/2, Help 1/2/3), `/` fokus search, `?` buka Help > Shortcuts,
  Esc menutup overlay/menu/dialog teratas (handler lokal tetap diprioritaskan),
  Ctrl+C scoped copy (fallback web: selection/clipboard), Ctrl+O add source
  (buka sidebar + dialog Browse), Ctrl+B toggle sidebar, Ctrl+A select all
  scoped. Shortcut tidak aktif saat fokus di input/textarea/select/contenteditable.
- **Help tab** (nav ke-8): sub-tab `About | Shortcuts | Tools`. About
  menjelaskan forlite (ringan, lokal/offline, evidence read-only, reader
  native, FTS5, timeline, artifacts, triage, report, tanpa telemetry/cloud)
  dan menampilkan versi dari `/api/state` (`CARGO_PKG_VERSION`), juga dipakai
  di brand topbar menggantikan `v1.0`. Shortcuts merender tabel dari registry
  (keycap + konteks + catatan platform). Tools adalah katalog faktual fitur
  per tab/sub-tab. Tanpa aset/link jaringan.
- Tanpa perubahan schema DB.

### 6.11 Desain M11 — Forensic carving native (selesai)

- **Scan**: `carve::scan(view, opts)` memindai `View` per chunk dengan
  overlap, mendeteksi signature + akhir JPEG (`FFD9`), PNG (`IEND` chunk),
  PDF (`%%EOF`), ZIP (`PK\x05\x06` EOCD) dan menghasilkan `CarvedHit {kind,
  offset, size}`; dihentikan bila `max_files`/total byte/file size tercapai
  (`truncated`). `extract_at` membaca byte hanya di rentang offset+size;
  `export_at` menulis `carved_<hex>.<ext>` ke folder tujuan dengan guard
  overwrite. Tidak ada penulisan ke evidence dan tanpa file temp carving.
- **API**: `POST /api/artifacts/carved` memindai semua volume siap yang tidak
  terkunci (skip LUKS locked/unknown dengan catatan), mengembalikan
  `{volumes_scanned, volumes_skipped, scanned_bytes, total_bytes, truncated,
  elapsed_ms, files:[{volume_id, source_id, kind, ext, offset, size,
  preview_url}], notes}`. `GET /api/artifacts/carved/info` mengembalikan
  metadata + mode preview (image/pdf/text/binary, data 256 KB) tanpa menulis
  file; `GET /api/artifacts/carved/raw` menyajikan byte dengan MIME;
  `POST /api/artifacts/carved/export` menulis ke `dest_dir` host.
- **UI**: `Artifacts > Deleted` menampilkan seksi sekunder **Carved** (header
  jumlah + statistik scan, badge `carved`, tabel kind/offset/size/volume),
  tombol `Carve` hanya muncul saat tab Deleted aktif dan case punya volume
  yang bisa discan; state loading/empty/error/notes. Klik baris membuka
  `CarvedPreview` di panel kanan: metadata tipe/MIME/size/offset/volume/source,
  tombol Export…, preview Image/PDF/teks/hex on demand. Export meminta folder
  tujuan via dialog Browse + konfirmasi overwrite.
- **Test**: `crates/forcore/tests/m11.rs` membangun fixture exFAT sintetis
  berisi JPEG/PNG/PDF/ZIP, memverifikasi scan/extract/export/overwrite/
  error/truncation dan membandingkan byte evidence sebelum-sesudah (tidak
  berubah).

## 7. Roadmap setelah M3

### M4 — kedalaman forensik & format (status: selesai sebagian, 2026-12-19)

Sudah dikerjakan (test: `crates/forcore/tests/m4_native.rs`, 5 test lulus):

- [x] NTFS native: MFT + fixup USA, `$STANDARD_INFORMATION`,
      `$FILE_NAME`, `$DATA` (resident/non-resident, data runs, sparse),
      record terhapus (flag IN_USE), ADS sebagai node `file:stream` dengan
      inode negatif, label `$VOLUME_NAME`; integrasi index/FTS/read/triage
      lewat `View` (jadi jalan di VDI/VMDK/qcow2/LVM/LUKS tanpa cache raw).
- [x] FAT12/16/32 native: LFN (termasuk entri terhapus), subdirektori,
      entri terhapus (`0xE5`, nama short 8.3 kehilangan huruf pertama), flag
      lowercase NTRes, label volume.
- [x] exFAT native: entry set file/stream/name, rantai FAT atau kontigu
      (`NoFatChain`), entri terhapus, label volume.
- [x] qcow2 v2/v3 native (cluster standar + zero cluster, L1/L2); compressed
      cluster, backing file, encryption, extended L2 -> fallback TSK.
- [x] Carver ringan (`carve.rs` + CLI `forlite carve <image> --out dir`):
      JPEG, PNG, PDF, ZIP (sampai EOCD + komentar), streaming per chunk,
      batas ukuran/jumlah/total, laporan offset sumber.
- [x] Ekstraksi teks: deteksi UTF-16 LE/BE (BOM atau NUL berselang) di
      `textindex.rs` lalu decode ke UTF-8 untuk FTS5.

Belum dikerjakan -> dipindah ke **Backlog** di bawah.

### M5 — Case shell & perbaikan workspace (selesai)

Rincian desain di 6.4.

- [x] Landing **Open case / New case** (tanpa host), case store/registry +
      API list/create/open/close/delete case; close -> landing.
- [x] Topbar 2 baris: `Forlite · <case> · v1.0` + nav teks kiri
      `Main | Overview | Timeline | Artifacts | Annotations | Triage | Report` +
      search kanan (Artifacts/Annotations ditambahkan di M9); Grep tidak jadi
      tab (raw scan jadi aksi sekunder di search bar + CLI).
- [x] Handle hide sidebar `>` di tepi kanan-tengah sidebar (tetap muncul saat
      tersembunyi).
- [x] Search 3 mode radio `File | Content | All`, default File.
- [x] Klik Timeline/Triage/Annotations (Tags/Notes)/Report/Search/raw scan
      hanya buka preview kanan, panel kiri stay (tidak redirect ke tree).
- [x] Raw scan: tanpa tombol close + tanpa header source, tabel flat
      full-size seperti timeline; klik hit -> detail/hex di kanan.
- [x] Context menu klik kanan custom: Copy + Select all scoped per section;
      Timeline/Triage/Annotations/Tags/raw scan punya **See in Main**; Main
      tree punya
      **Download file** / **Download folder** dengan dialog folder tree host
      interaktif + endpoint export streaming/progress.
- [x] Report interaktif (dari JSON) dengan item clickable ke preview kanan;
      unduh md/html/json tetap ada.

### M6 — File inspector: metadata, waktu, hash (selesai)

Rincian desain di 6.5.

- [x] API node lengkap dengan atime/ctime/crtime + deteksi tipe/MIME.
- [x] Hash SHA-256 + MD5 lazy streaming + cache `hash_cache` (tanpa NSRL).
- [x] Panel kanan Main dikelompokkan: identitas/tipe, waktu (created/accessed/
      modified/changed), hash.
- [x] Tab Metadata ala exiftool (native EXIF/PNG/PDF/OOXML + fallback
      exiftool opsional).

### M7 — Viewer tambahan di preview (selesai)

Rincian desain di 6.6.

- [x] Tab preview: Text | Hex | Metadata | Strings (+ tab kontekstual).
- [x] Strings viewer (ASCII + UTF-16).
- [x] Image viewer (PNG/JPEG/GIF/WebP/BMP, SVG aman, zoom).
- [x] Archive viewer (zip/tar/tar.gz/gz/xz/zstd, daftar entri + preview entri,
      guard anti zip-bomb).
- [x] Document viewer (PDF fallback embed browser; OOXML docx/xlsx/pptx basic).

### M8 — Overview dashboard + tambahan preview inspector (selesai)

Rincian desain di 6.7 dan 6.8.

- [x] `/api/overview` + cache/invalidasi.
- [x] Tab Overview di antara Main & Timeline: KPI cards, histogram timeline,
      distribusi tipe, distribusi ukuran, per-volume stats, daftar file
      terbesar/terbaru/tag/triage/volume terkunci; klik -> tab/preview.
- [x] Grafik SVG inline ringan, empty state, performa query diuji pada case
      besar.
- [x] Preview head: chip tag + input tambah tag di samping judul file; hapus
      baris tag terpisah di bawah metadata.
- [x] Meta grouped padat: identity 3 kolom (Type/MIME/Size, Mode/Status/Inode,
      Owner span penuh), Time 2×2, Hash full-width, spacing dirapikan.
- [x] Splitter horizontal draggable antara meta dan tabs+body; min/max clamp,
      keyboard, double-click reset, persist `forlite.metaHeight`.

### M9 — Lightweight forensic modules (selesai, setelah M8 sebelum M10)

Rincian desain di 6.9. Scope inti:

- [x] Extension/signature mismatch detector (magic vs ekstensi) + badge di
      preview, daftar di Overview/Triage, masuk report.
- [x] Deteksi file/container terenkripsi (ZIP, PDF, Office OLE, VeraCrypt/
      TrueCrypt; LUKS sudah ada) — label/temuan saja, tanpa cracking.
- [x] Catatan analis per node (tabel `note` aditif, schema v6; editor di
      preview; report/Overview; searchable).
- [x] Rules file menarik (Interesting Files) yang bisa dikonfigurasi, masuk
      Triage/Overview/report.
- [x] Viewer email EML/MBOX native: parser + **daftar pesan di
      `Artifacts > Email`** (klik baris -> detail/lampiran di preview) dan tab
      kontekstual `Email`; cache hasil parse di tabel aditif; limit
      ukuran/jumlah; PST/OST tidak didukung.
- [x] Web artifacts Chrome/Chromium + Firefox: `Artifacts > Web` dengan
      sub-tab `History | Downloads | Bookmarks | Search`; kolom host dari URL;
      baca DB read-only via salinan aman + sidecar WAL/SHM; schema tak dikenal
      dilewati; cache hasil parse dan invalidasi saat source berubah.
- [ ] Kandidat lanjutan (opsional, icebox/backlog non-milestone): registry
      hive Windows dasar, entity/keyword hits, cookies metadata, network
      artifacts, thumbnail/gallery gambar. EXIF metadata tetap di tab Metadata
      preview, bukan katalog.

### Polish pasca-M9 (selesai, sebelum M10)

- [x] Overview redesign: 6 KPI tile, activity timeline hero (bucket aktif
      diselaraskan dari mtime pertama, celah kosong dilewati, bucket terakhir
      berhenti di aktivitas terakhir, label jam/tanggal aktual), File types
      donut card terpisah tanpa legend (modal ikon jendela berisi full chart
      + penjelasan; tanpa file sizes), Per volume histogram vertikal
      allocated/deleted, pill triage, banner kondisional, palet cerah
      non-biru (`--chart-1..7`), kartu chart sama tinggi (donut + histogram
      mengisi kartu), selector All/single source lewat overlay tombol gear
      di atas baris KPI (OK/Cancel, klik luar = Cancel;
      `/api/overview?source_id=`).
- [x] Progress bar indexing berbasis SSE di Landing (Create case) dan sidebar
      workspace (Add & index); `api_add_source` memakai
      `add_source_opts_progress`, skala progress 0–100.
- [x] Hapus source dari case lewat tombol di sidebar SOURCES + modal
      konfirmasi custom. `DELETE /api/sources/{id}` menghapus source, volume,
      node, tag, note, hash/artifact cache, baris `node_fts`, dan cache kerja
      source di `.cache` case; file evidence asli tidak disentuh.

### Backlog (daftar ide; di luar milestone, tidak dijadwalkan)

Bukan tahap pengerjaan dan tidak wajib diselesaikan sebelum M10/Mx. Ini hanya
daftar hal yang belum dijadwalkan; kalau nanti salah satu item dibutuhkan,
item itu bisa dikerjakan terpisah atau dijadikan milestone baru. Kalau tidak
dibutuhkan, boleh tetap ada di daftar.

**Format & forensik (sisa M4)**
- [ ] E01/EWF native, VHDX native, VMDK compressed/streamOptimized dan
      snapshot berantai; qcow2 compressed cluster/backing file native.
- [ ] NTFS `$UsnJrnl`/`$LogFile`, `$DATA` terkompresi/terenkripsi native.
- [ ] LVM multi-PV, thin pool/snapshot/RAID.
- [ ] Parser arsip lebih dalam & deteksi polyglot/magic lanjutan.
- [ ] File > 8 MB diekstrak bertahap untuk FTS (saat ini tetap dibatasi
      8 MB / 256 KB); OCR tetap tidak didukung.

**Artefak opsional (tidak dijadwalkan)**
- [ ] Registry hive Windows dasar (OS info, user accounts, installed programs,
      USB devices, recent documents).
- [ ] Entity/keyword hits (IP/email/phone/URL, literal/regex keyword lists),
      cookies metadata, network artifacts (PCAP/DNS cache/hosts),
      thumbnail/gallery gambar.

**v2 (ditunda)**
- [ ] Analisis memory dump (profil OS, strings terstruktur, proses), timeline
      lanjutan (korelasi multi-source), plugin.

**Tidak diadopsi**
- Call logs/contacts/SMS mobile, NSRL/hashset hits, SQLite viewer generik,
  EXIF metadata aggregate.

### M10 — Deleted artifacts, Timeline Cluster, shortcut, Help (selesai, setelah M9 sebelum M11)

Rincian desain di 6.10. Scope inti:

- [x] `Artifacts > Deleted`: sub-tab baru (Email | Web | Deleted) yang membaca
      langsung `node.deleted=1` dari DB index, daftar file terhapus dengan
      filter teks/source, klik preview + context menu, API
      `/api/artifacts/deleted`; tanpa carving/recovery.
- [x] `Timeline > List | Cluster`: sub-tab Cluster berisi chart Event Cluster
      SVG (agregasi SQL per bucket waktu), hover tooltip, klik bucket untuk
      drill ke List terfilter rentang, brush/reset; API
      `/api/timeline/cluster`; List tetap seperti sekarang.
- **Navigasi shortcut** (dari registry `shortcuts.ts`):
  - `Ctrl+1..8`: pindah top-level tab `Main | Overview | Timeline |
    Artifacts | Annotations | Triage | Report | Help`.
  - `Alt+1..x`: pindah sub-tab di dalam tab aktif yang punya sub-tab:
    - Timeline: `1` List, `2` Cluster.
    - Artifacts: `1` Email, `2` Web. (Deleted opsional lewat fitur M14).
    - Annotations: `1` Tags, `2` Notes.
    - Help: `1` About, `2` Shortcuts, `3` Tools.
  - `/`: fokus ke kotak search (di luar field).
  - `?`: buka Help > Shortcuts.
  - `Esc`: tutup overlay/menu/dialog teratas (handler lokal yang ada tetap
    dipertahankan/diprioritaskan).
  - `Ctrl+C`: **scoped drag handling** — menyalin seleksi yang hanya
    berlaku di section tempat klik kanan (tidak lintas section). Di versi
    web diberi tanda tapi akan divalidasi saat build Tauri; di desktop
    (Tauri) fitur ini langsung bekerja dengan permission lengkap.
  - `Ctrl+O`: add source / index (otomatis membuka sidebar bila tersembunyi
    lalu membuka dialog Browse folder/file, sama dengan alur Add source yang ada).
  - `Ctrl+B`: toggle sidebar (sudah ada, dipindah ke registry).
  - `Ctrl+A`: select all scoped section (sudah ada, dipindah ke registry;
    perilaku scoped tidak berubah).
- **Help tab** (nav ke-8) dengan sub-tab `About | Shortcuts | Tools`:
  - **About**: penjelasan forlite (tool forensic yang ringan,
    lokal/offline, evidence read-only, native reader image/FS, indexing +
    FTS5, timeline, artifacts, triage, report; tanpa telemetry/cloud),
    **cek versi terbaru dari GitHub** (mengambil dari `/api/state`
    field `version` atau `CARGO_PKG_VERSION`), menggantikan hardcode `v1.0`
    di brand topbar. Tanpa link/aset jaringan.
  - **Shortcuts**: tabel dari registry `shortcuts.ts`, dikelompokkan
    (Navigasi, Pencarian, Panel, Dialog/Overlay), keycap styling, keterangan
    konteks (tidak aktif saat mengetik di input), dan catatan platform.
    Ikut otomatis berubah bila registry berubah.
  - **Tools**: katalog fungsi per tab/sub-tab/tool, dikelompokkan:
    - Main (sidebar SOURCES, tree, search File/Content/All, Raw scan,
      preview Text/Hex/Metadata/Strings/Image/Archive/Document/Email,
      inspector metadata/waktu/hash, tag/note, context menu, export/download).
    - Overview (KPI, activity timeline, file types, per volume, triage pill,
      filter source via gear).
    - Timeline (`List`, `Cluster`).
    - Artifacts (`Email`, `Web` > History/Downloads/Bookmarks/Search,
      `Deleted` bila ada).
    - Annotations (`Tags`, `Notes`, case note).
    - Triage (flags, suspicious names, extension mismatch, encrypted,
      interesting files, deleted, modal Rules, scan).
    - Report (report interaktif + export Markdown/HTML/JSON).
    - Help (`About`, `Shortcuts`, `Tools`).
  - Semua teks Help dalam bahasa Inggris, faktual, dan hanya menyebut fitur
    yang benar-benar ada.
- Polish akhir, benchmark ulang, dokumentasi.
- [x] Test `crates/forcore/tests/m10.rs`, verifikasi UI, update README/PLAN,
      commit `M10: ...`.

### M11 — Forensic carving (selesai, setelah M10, sebelum MX)

**Hanya native Rust signature scan** — scan View untuk JPEG/PNG/PDF/ZIP, tampilkan daftar di Artifacts > Deleted > Carved, preview metadata/preview kecil. **TIDAK menggunakan PhotoRec** dan tidak memerlukan binary eksternal. Prinsip: lightweight, read-only evidence, bisa dijalankan di web maupun desktop.

- [x] `Carving signatures` (JPEG, PNG, PDF, ZIP) di View: mendeteksi tanda
      akhir (SOF/EOF, %%EOF, PK\x05\x06) dan mengekstrak offset+size; menampilkan
      sebagai daftar item (mirip `carve.rs` CLI tapi hanya preview di UI, export
      ke direktori host opsional via dialog konfirmasi).
- [x] `Artifacts > Deleted` -> sub-item `Carved`: menampilkan file hasil carving
      sebagai baris terpisah di bawah/sekunder daftar deleted, dengan badge
      `carved`; klik preview menampilkan metadata (tipe, offset, size) dan
      preview gambar/teks jika bisa dibaca tanpa full recovery.
- [x] `Timeline` tetap tanpa perubahan schema baru (M10 sudah siap).
- [x] API `/api/artifacts/carved` (opsional, bila dibutuhkan di MX) atau
      langsung gunakan `forcore::carve::carve` di server-side dengan out_dir
      temp; response berisi `files: [{kind, ext, offset, size, preview_url}]`.
- [x] UI: tombol `Carve` di toolbar Artifacts (hanya muncul bila case punya
      volume yang bisa discan); loading state, empty state, error state.
- [x] Test `crates/forcore/tests/m11.rs`: fixture volume dengan file JPEG/PNG/
      PDF/ZIP di ekstrak; preview di UI; export ke temp folder; cleanup; verifikasi
      tidak menyentuh evidence asli. Tanpa PhotoRec.

### M12 — MCP server / AI agent bridge (desain disetujui, implementasi next session)

Tujuan: Forlite dipakai AI agent lewat Model Context Protocol. Agent hanya
terhubung ke **case yang sedang terbuka**, bukan semua case. Evidence tetap
read-only; tool tulis hanya mengubah data analis di case DB. Tetap offline dan
hanya loopback.

**Arsitektur Rust**
- Crate baru `crates/formcp`, binary `forlite-mcp`. Library: `rmcp` (SDK MCP
  resmi Rust), `tokio`, `serde`, `reqwest`, `anyhow`, `tracing`.
- Transport v1: **stdio** saja. Tidak membuka port baru dan tidak bind ke
  non-loopback.
- Data diambil lewat API `forserver` di `127.0.0.1` dengan token sesi. Saat
  case dibuka, `forserver` menulis runtime file `~/.forlite/active.json`
  (chmod 600) berisi port, token, pid, `case_id`, dan `case_path`. Saat case
  ditutup, file dihapus/diperbarui.
- `forlite-mcp` membaca runtime file itu (opsi `--state-file` / env
  `FORLITE_STATE_FILE`). **Tidak ada parameter `case_id`** di tool/resources.
  Tidak ada tool list/open/close case. Kalau tidak ada case terbuka, semua
  tool membalas error yang jelas. Kalau case ditutup saat MCP berjalan,
  panggilan berikutnya gagal sampai case dibuka lagi.
- Modul: `main.rs`, `transport.rs`, `tools.rs`, `resources.rs`, `prompts.rs`,
  `audit.rs`, `install.rs`; sisi server: modul baru
  `crates/forserver/src/mcp_api.rs` (route `/api/mcp/*`).
- Tool tulis **auto-allow** hanya untuk `add_tag` dan `add_note` (selalu
  terdaftar, tanpa flag opt-in) karena hanya menambah data analis, bukan
  evidence. `delete_note` tidak diekspos di v1 (penghapusan oleh agent terlalu
  destruktif untuk auto-allow); evidence tetap tidak pernah ditulis. Tetap tidak
  ada tool unlock LUKS, export, delete source, carve, atau write ke evidence.

**Kontrak runtime `active.json`**
- Lokasi default `~/.forlite/active.json`; directory `~/.forlite` dibuat dengan
  mode `0700`, file ditulis dengan mode `0600`.
- Skema (JSON, `schema_version: 1`):
  `{ "schema_version": 1, "port": <u16>, "token": "<sesi>", "pid": <u32>,
  "case_id": "<id>", "case_path": "<path absolut>", "opened_at": <unix>,
  "updated_at": <unix> }`.
- Ditulis oleh `forserver` setiap case dibuka/dibuat atau saat start dengan
  `--case`. Pakai **atomic write**: tulis file temp di directory yang sama,
  `sync_all`, rename menimpa, lalu chmod `0600`; jangan pernah menulis token ke
  log. Saat case ditutup/server shutdown, hapus file **hanya jika** `pid` +
  `port` + `token` di file masih milik proses itu.
- Multi-instance: hanya ada satu slot aktif; instance yang terakhir membuka case
  menang. Instance lama yang ditutup tidak boleh menghapus state milik instance
  baru. Jika file menunjuk instance yang sudah mati, `formcp` melaporkan
  `STALE_STATE` dan tidak menghapus file serta tidak mencari case lain.
- `forlite-mcp` membaca file ulang pada setiap tool/resource call (tidak
  meng-cache selamanya), memvalidasi `schema_version`, field wajib, path file,
  dan pid hidup bila bisa dicek. File hilang/invalid → `NO_ACTIVE_CASE` /
  `STALE_STATE`; HTTP 401 → `UNAUTHENTICATED`; case ditutup di tengah sesi
  membuat panggilan berikutnya gagal, bukan jatuh ke case lain.

**Kontrak HTTP `forserver` ↔ `forlite-mcp`**
- Auth selalu header `x-forlite-token: <token sesi>`; token tidak pernah lewat
  query string atau dicatat di audit log.
- Endpoint baru read-only di bawah `/api/mcp/*` (memakai `forcore` langsung;
  endpoint UI lama tidak diubah). Route dan tool:

| Method + endpoint | Tool / resource | Parameter | Hasil |
|---|---|---|---|
| `GET /api/mcp/state` | `case_state`, resource `summary` | — | state case ringkas + source/volume |
| `GET /api/mcp/overview` | `get_overview` | `source_id?` | overview ringkas |
| `GET /api/mcp/tree` | `list_tree` | `volume_id`, `path="/"`, `limit=25`, `cursor?` | list entry |
| `GET /api/mcp/search` | `search` | `q`, `mode="all"`, `source_id?`, `volume_id?`, `limit=25`, `cursor?` | list node + snippet |
| `GET /api/mcp/file` | `read_file` | `volume_id`, `path`, `mode="text"`, `offset=0`, `length?`, `limit?` | konten terbatas |
| `GET /api/mcp/timeline` | `timeline` | `from?`, `to?`, `source_id?`, `deleted=false`, `limit=25`, `cursor?` | list event |
| `POST /api/mcp/triage` | `run_triage` | body `{quick=true, source_id?}` | ringkasan triage |
| `GET /api/mcp/triage/findings` | `triage_findings` | `type`, `q?`, `source_id?`, `limit=25`, `cursor?` | list finding |
| `POST /api/mcp/grep` | `grep_raw` | body `{pattern?|patterns?, source_id?, volume_id?, limit=20, context_bytes=0}` | list hit |
| `GET /api/mcp/artifacts` | `list_artifacts` | `type`, `subtype?`, `q?`, `source_id?`, `limit=25`, `cursor?` | list artifact |
| `GET /api/mcp/annotations` | `list_annotations` | `kind`, `q?`, `node_id?`, `limit=25`, `cursor?` | list tag/note |
| `POST /api/tags` (existing) | `add_tag` | body `{node_id, label}` | `{id, node_id, label}` |
| `POST /api/notes` (existing) | `add_note` | body `{node_id, body}` | `{id, node_id}` |

- **Envelope list** (semua endpoint ber-`items`):
  `{ "items": [...], "returned": <n>, "truncated": <bool>,
  "next_cursor": "<opaque>" }`; `next_cursor` hanya ada saat `truncated=true`.
  `returned == items.len()`. `total` opsional hanya bila sudah tersedia tanpa
  scan tambahan (jangan menambah query berat hanya untuk `total`).
- **Cursor**: opaque base64url dari JSON `{"v":1,"o":<offset>}`; offset 0-based.
  Cursor invalid/versi salah → `INVALID_ARGUMENT`. Urutan stabil: tree `name
  COLLATE NOCASE, id`; timeline `mtime DESC, node_id DESC`; annotations
  `id DESC`; findings mengikuti urutan laporan triage terakhir. Perubahan case di
  antara halaman boleh menggeser offset (didokumentasikan, tidak perlu snapshot).
- **Limit & clamp**: list default 25, max 100; `grep_raw` default 20, max 100;
  `run_triage` hanya top 5 per kategori (boleh `top<=10`, max 10), tidak pernah
  daftar lengkap. Nilai di atas max di-clamp dan ditandai `truncated`.
- **`read_file`**: mode `text` default `length=16384` (max 65536); mode `hex`
  default `length=512` (max 4096), output baris offset+hex+ASCII (bukan base64);
  mode `strings` default `limit=50` (max 200); mode `email` default `limit=20`
  pesan (max 50), body per pesan dipotong 2048 byte. Respons
  `{ "volume_id", "path", "size", "mode", "offset", "data"|"items", "truncated",
  "next_offset"? }`; `next_offset` ada bila masih ada byte/halaman.
- **`case_state`** minimal: versi server, `schema_version`, `case_id`,
  `case_title`, `case_path`, jumlah node/file/dir/deleted, daftar source
  ringkas + volume (`id`, `idx`, `label`, `fs_type`, `locked`, `files`, `dirs`,
  `deleted`), dan `triage_at` terakhir bila ada. **`get_overview`** hanya
  proyeksi ringkas: totals KPI, histogram max 72 bucket, top 8 ekstensi, top 5
  file terbesar/terbaru, ringkasan triage, volume terkunci; tanpa daftar
  notes/tags penuh.
- **Triage**: `POST /api/mcp/triage` menjalankan `triage::run` (rules aktif +
  key LUKS yang sudah di-unlock di memori), menyimpan hasil ke
  `case.last_triage`, lalu membalas `{counts:{flags,flag_candidates,suspicious,
  mismatch,encrypted,interesting,deleted}, top:{...maks 5 per kategori},
  notes:[maks 20], elapsed_ms}` tanpa array `flags`/`deleted` lengkap.
  `triage_findings` membaca `last_triage` (tidak menjalankan ulang); jika belum
  ada → `NO_TRIAGE`. `type=flags` menyertakan `confidence` (`high`/`candidate`).
- **Grep raw**: default tanpa context (`context_bytes=0`, max 64); minimal satu
  `pattern`/`patterns` (maks 16 pattern, tiap pattern max 128 byte); hit maks
  100; beri batas waktu 30 detik dan balas `timed_out` bila tercapai. Tool ini
  hanya scan read-only, tidak menulis cache.
- **Artifacts**: `type=email|web|deleted|carved`. `email`/`web` memakai cache
  artifact yang sudah ada atau scan on-demand tanpa menulis evidence;
  `deleted` dari DB; `carved` hanya membaca cache hasil carve yang sudah ada
  (tidak memicu scan carve penuh dari MCP).
- **Error HTTP → MCP**: `200` JSON sukses; error selalu JSON
  `{ "code": "...", "message": "<pendek>" }` tanpa stack trace. Kode:
  `NO_ACTIVE_CASE` (409), `STALE_STATE` (409), `UNAUTHENTICATED` (401),
  `INVALID_ARGUMENT` (400), `NOT_FOUND` (404), `NO_TRIAGE` (409),
  `TIMEOUT` (504), `BACKEND_ERROR` (500). `formcp` meneruskan `{error:{code,
  message}}` sebagai tool result dengan `isError:true`.
- Hasil tool MCP berupa **satu** item `content[type=text]` berisi JSON ringkas;
  jangan mengisi `structuredContent` dengan payload yang sama (dobel token).
  Timeout HTTP `formcp`: 10 detik untuk read/list, 120 detik untuk triage/grep.
- Anotasi MCP: semua tool read-only (`case_state` … `list_annotations`)
  `readOnlyHint:true, destructiveHint:false, idempotentHint:true,
  openWorldHint:false`; `add_tag`: `readOnlyHint:false, destructiveHint:false,
  idempotentHint:true, openWorldHint:false`; `add_note`: `readOnlyHint:false,
  destructiveHint:false, idempotentHint:false, openWorldHint:false`.

**Prinsip efisiensi token**
- Tool definitions dirampingkan: 22 tool lama dikonsolidasikan menjadi **13
  tool** (11 read + 2 write). Deskripsi tool singkat dan jelas; jangan menaruh
  contoh panjang di schema.
- **Summary-first**: tool berat (`run_triage`, `get_overview`, `grep_raw`) hanya
  mengembalikan ringkasan + item teratas secara default. Detail diambil lewat
  tool drill-down yang paginated.
- **Default limit kecil** (20–25) dengan `total`, `returned`, `truncated`, dan
  `next_cursor`/`next_offset`; maksimum 100 untuk list/search/timeline/artifacts.
  Jangan pernah mengembalikan 500 item sekaligus.
- **Payload ringkas**: hilangkan field null/duplikat (`skip_serializing_if`),
  jangan kirim base64, jangan ulangi metadata source/volume per baris.
- **Batas keras byte**: `read_file` mode teks default 16 KB (maks 64 KB, hanya
  jika diminta eksplisit), hex default 512 B (maks 4 KB), strings default 50
  item (maks 200), email default 20 pesan.
- **Error pendek** `{code, message}` tanpa stack trace/backtrace.
- Server `instructions` singkat berisi alur kerja (`overview → search → read →
  annotate`) supaya agent tidak perlu tool eksplorasi tambahan.
- Gunakan MCP tool annotations: `readOnlyHint`, `destructiveHint` (false untuk
  add_tag/add_note), `idempotentHint` (add_tag), `openWorldHint: false`.

**Tools read-only (hasilin konsolidasi)**

| Tool | Fungsi | Input utama | Balasan ringkas |
|---|---|---|---|
| `case_state` | Info case terbuka, versi, status indexing, ringkasan source+volume, status LUKS, jumlah node, timestamp triage terakhir | — | JSON state + source/volume ringkas |
| `get_overview` | KPI, tipe file, ukuran, histogram per volume, file terbesar/terbaru, ringkasan triage | `source_id?` | JSON overview ringkas |
| `list_tree` | Isi satu folder | `volume_id`, `path="/"`, `limit=25`, `cursor?` | entry: nama, path, kind, size, mtime, deleted |
| `search` | Cari nama/path dan/atau isi file | `q`, `mode="all"|"name"|"content"`, `source_id?`, `volume_id?`, `limit=25`, `cursor?` | daftar node + snippet (hanya mode content) |
| `read_file` | Baca file dengan mode terbatas | `volume_id`, `path`, `mode="text"|"hex"|"strings"|"email"`, `offset?`, `length?`, `limit?` | metadata file + konten/string/email terbatas + `truncated` |
| `timeline` | Event timeline (mtime) | `from?`, `to?`, `source_id?`, `deleted?`, `limit=25`, `cursor?` | event ringkas: waktu, path, size, source |
| `run_triage` | Jalankan triage read-only, ringkasan saja | `quick=true`, `source_id?` | counts per kategori + catatan + maks 5 item teratas per kategori |
| `triage_findings` | Drill-down temuan triage | `type="flags"|"suspicious"|"mismatch"|"encrypted"|"interesting"|"deleted"`, `q?`, `source_id?`, `limit=25`, `cursor?` | daftar finding ringkas, paginated |
| `grep_raw` | Raw scan byte volume (Aho-Corasick) | `pattern`/`patterns`, `source_id?`, `volume_id?`, `limit=20`, `context_bytes?` | offset + context pendek (opsional, maks 64 B) |
| `list_artifacts` | Artifacts: email, web, deleted, carved | `type`, `subtype?`, `q?`, `source_id?`, `limit=25`, `cursor?` | daftar artifact ringkas |
| `list_annotations` | Tag dan catatan analis | `kind="tag"|"note"`, `q?`, `node_id?`, `limit=25`, `cursor?` | daftar annotation + path/node |

Tool lama yang digabung/dihapus: `list_sources` → `case_state`; `search_names` +
`search_content` → `search`; `read_text` + `read_hex` + `get_strings` +
`read_email` → `read_file`; `list_tags` + `list_notes` → `list_annotations`;
`timeline_cluster` dan `get_file_info` dihapus (metadata ada di `list_tree` /
`read_file`); `get_report` dihapus dari daftar tool — report lengkap tetap
tersedia lewat CLI/export atau resource on-demand, bukan dump ke konteks agent.

**Tools tulis (auto-allow)**

| Tool | Fungsi | Input |
|---|---|---|
| `add_tag` | Tambah tag ke node (idempoten) | `node_id`, `label` |
| `add_note` | Tambah catatan analis | `node_id`, `body` |

**Resources & prompts**
- Resource on-demand (tidak auto-inject konten besar, tidak perlu didaftarkan
  sebagai tool terpisah):
  - `forlite://case/summary` → `/api/mcp/state` + `/api/mcp/overview` versi
    sangat ringkas (state + totals + lock + sumber/volume; tanpa top list).
  - `forlite://case/triage/latest` → ringkasan `case.last_triage` (counts +
    top 3 per kategori + notes maks 10); `NOT_FOUND`/`NO_TRIAGE` bila belum ada.
  - `forlite://case/notes` → `list_annotations(kind=note, limit=20)` ringkas.
- Prompt singkat (maks 3): `triage_case`, `timeline_summary`,
  `artifact_review`. Prompt hanya mengarahkan urutan tool dan tidak
  meng-embed data kasus. `find_flag` tidak perlu prompt terpisah karena alur
  `search`/`read_file` sudah jelas di server instructions.

**Urutan implementasi (satu agent)**
1. Tambah modul `mcp_api.rs` + route `/api/mcp/*` dan unit test handler dengan
   `forserver` test app; jangan ubah response endpoint UI yang sudah ada.
2. Tambah penulisan/penghapusan `active.json` atomic di lifecycle buka/tutup
   case dan test multi-instance + file milik proses lain.
3. Implement `crates/formcp`: loader state, klien HTTP bertoken, schema 13
   tool + annotations, formatter envelope/error, resource, prompt, audit JSONL.
4. Implement UI/dialog MCP + harness install/disconnect (bagian di bawah) setelah
   server stdio lulus test lokal.
5. Jalankan acceptance test end-to-end dengan case sintetis.

**Batas, keamanan, audit**
- Batas output mengikuti Prinsip efisiensi token di atas: default kecil,
  `truncated` + cursor selalu ada saat dipotong. Tool berat (`grep_raw`,
  `run_triage`, `read_file`) dibatasi keras; `run_triage` tidak pernah
  mengembalikan daftar lengkap secara default.
- Tool tidak menerima/mengembalikan passphrase atau kunci LUKS. Evidence tidak
  pernah ditulis.
- Audit log JSONL di folder case (`mcp_audit.jsonl`): waktu, nama tool, argumen
  tanpa rahasia (argumen dipotong bila panjang), ukuran hasil, durasi, status.

**Sekali klik Run MCP + auto-connect ke harness**
- Tombol/dialog MCP di UI menampilkan status server + case terbuka, mendeteksi
  harness yang terpasang, lalu satu tombol **Install & connect** menulis/merge
  entri `forlite` saja: Claude Code, Claude Desktop, Cursor, Codex, OpenCode,
  hermes-agent, dan pi (path config dideteksi saat implementasi).
- Setiap perubahan config: backup file lama, atomic write, idempoten; dialog
  menampilkan file yang diedit. Tombol **Disconnect** menghapus entri `forlite`
  saja.
- Fallback manual selalu ada: command stdio `forlite-mcp --state-file
  ~/.forlite/active.json` dan snippet JSON/TOML siap copy, plus
  `forlite-mcp print-config` untuk harness yang tidak dikenali.
- Config stdio: command `forlite-mcp`, env `FORLITE_STATE_FILE` (default
  `~/.forlite/active.json`).

**Test yang direncanakan (definition of done)**
- `forserver`: test `/api/mcp/*` dengan case sintetis untuk auth header (401),
  `NO_ACTIVE_CASE`, boundary `limit`/cursor (`truncated`, `next_cursor`,
  cursor invalid), clamp `read_file` (16 KB teks/512 B hex/limit strings),
  `run_triage` tidak mengembalikan array panjang > top 5, `triage_findings`
  paginated + `NO_TRIAGE`, `grep_raw` context max 64 dan hit max, `add_tag` idempoten,
  `add_note` menambah note.
- `forlite-mcp`: integration stdio client lokal tanpa tool eksternal — binding
  ke case terbuka, ganti state file saat server lain membuka case, file stale/pid
  mati → `STALE_STATE`, case ditutup → error berikutnya, 13 tool terdaftar dengan
  annotations benar, hasil satu text JSON tanpa `structuredContent` dobel,
  resource/prompt termuat, audit JSONL tidak memuat token/passphrase, ukuran
  output mematuhi batas, dan merge/backup config harness di temp dir idempoten.
- Test negatif: argumen asing/kurang, `volume_id`/`node_id` tidak ada, evidence
  tetap tidak berubah (hash file evidence sebelum/sesudah test).
- Tetap offline dan hanya loopback; `cargo test --workspace` dan build web lolos.

### M13 — Tauri desktop app (setelah MX, sebelum Mx)

Binary `forlite-desktop` (Tauri wrapper) yang memanggil server lokal,
menyematkan SPA, dan menawankan fitur forensic lengkap termasuk navigasi
shortcut yang sudah terintegrasi dari registry.

- Tauri wrapper memanggil/menyematkan server lokal + auto-shutdown.
- Fitur utama: case management, search (File/Content/All), timeline,
  overview (KPI + activity timeline hero), artifacts (Email | Web | Deleted),
  triage (flags, suspicious names, extension mismatch, encrypted,
  interesting files, deleted), report (Markdown/HTML/JSON).
- **Validasi shortcut dari registry**: kemampuan `Ctrl+1..8`, `Alt+1..x`,
  `Ctrl+C` scoped, `/`, `?`, `Esc` diuji secara manual di lingkungan
  desktop (Tauri) dan web; hasil diverifikasi cocok dengan daftar registry.
- **Perbaikan drag/copy di section**: di lingkungan desktop (Tauri),
  `Ctrl+C` hanya menyalin seleksi yang terfilter per-section (scoped).
  Versi web: catatan bahwa drag seleksi bisa keluar batas section (melewati
  batas scoped section), akan divalidasi lebih lanjut pada build mendatang;
  catatan ini hanya buat dokumentasi antar tim, bukan rilis pengguna.
- **About versi terbaru**: menyediakan mekanisme cek versi dari GitHub/
  server (`/api/state`), agar pengguna selalu tahu mereka menggunakan versi
  forlite terbaru. Jika versi baru tersedia, ditampilkan peringatan di
  splash screen atau sidebar footer.
- **Catatan migrasi dari versi web ke desktop**: panduan singkat untuk
  pengguna versi web yang ingin pindah ke desktop app, termasuk perbedaan
  perilaku shortcut (`Ctrl+C` scoped di desktop vs web) dan fitur tambahan
  yang ada di desktop (case management penuh, export massal, dll.).
- Benchmark ulang, dokumentasi rilis, update README + PLAN.
- Verifikasi manual dengan image buatan `cryptsetup` (LUKS1 PBKDF2, LUKS2
  PBKDF2, LUKS2 Argon2id) dan UI lewat headless Chrome/CDP di `/tmp/fortest`
  (tidak masuk repo).
- Semua test `cargo test --workspace --release`, build web (`cd web &&
  npm run build`) sebelum build server, uji endpoint/UI, cek `git status`.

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
  - `crates/forcore/tests/m4_native.rs` — fixture NTFS & exFAT sintetis
    buatan Rust (termasuk file terhapus, ADS, data non-resident), FAT via
    `mkfs.fat`+mtools, qcow2+ext4 via `qemu-img`+`mkfs.ext4`, carver, dan
    UTF-16; tool sistem yang tidak ada -> skip.
  - `crates/forcore/tests/m5_m6_m7.rs` — case registry create/list/delete &
    validasi id, export file/folder/overwrite/path traversal, tipe/MIME,
    metadata PNG/JPEG/PDF/OOXML, MD5/SHA-256 + `hash_cache` cascade, strings
    ASCII/UTF-16 + limit, arsip zip/tar/gz/xz/zstd/tar.gz + guard ekstraksi,
    OOXML docx/xlsx/pptx + legacy. Case API server/switch kunci LUKS dan
    interaksi UI (context menu/scoped select) belum punya test otomatis; UI
    juga belum diuji lewat headless Chrome pada perubahan ini.
  - `crates/forcore/tests/m10.rs` — 2 test: `cluster::build` (bucket
    hour/day/week, filter source/rentang, validasi source, merge >72 bucket)
    dan `Db::deleted_files` (hanya file deleted, filter teks/source, limit).
  - `crates/forcore/tests/m11.rs` — 1 test: fixture exFAT sintetis berisi
    JPEG/PNG/PDF/ZIP; `carve::scan`, `extract_at`, `export_at` (tulis file),
    overwrite guard, error input, truncation `max_files`, dan byte evidence
    sebelum-sesudah sama.
  - `crates/forcore/tests/m9.rs` — 11 test untuk M8/M9 + polish pasca-M9:
    agregasi overview + triage counts, forensics mismatch/encryption/rules,
    note CRUD/search/cascade, artifact cache (hit path + clear), parser
    EML/MBOX + tab data, scan email dari fixture exFAT sintetis, parser
    Chrome/Firefox SQLite/JSON + scan case, recovery WAL sidecar lewat
    salinan temp, `ops::remove_source` (row source/volume/node/tag/note/FTS
    dan artifact cache terhapus; source lain + file evidence asli utuh),
    histogram aktivitas (bucket selaras mtime pertama, celah kosong dilewati,
    bucket terakhir berhenti di aktivitas terakhir), dan
    `overview::build_for_source` (statistik, timeline, ekstensi, daftar,
    tag/note terfilter satu source + error untuk source tak dikenal). UI
    M8/M9 + redesign overview/progress/modal diverifikasi lewat
    `npm run build` (tsc) + smoke test endpoint server; belum ada test
    browser headless di repo.
  - UI M10/M11 (Help About/Shortcuts/Tools, Timeline Cluster, Artifacts
    Deleted + Carved + preview gambar, shortcut Ctrl+3/Alt+2/Alt+3/`?`/`/`)
    diverifikasi lewat `npm run build` + endpoint smoke test + headless
    Chrome/CDP di /tmp (tidak masuk repo); screenshot diperiksa visual.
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
4. Pesan UI/log/perintah dalam bahasa Inggris (keputusan redesign; dokumen
   lama menyebut Indonesia). Komentar kode ringkas.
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
9. Landing case-first adalah alur masuk tetap: jangan menambah shortcut yang
   langsung masuk workspace tanpa melalui Open/New case (kecuali CLI `--case`).
10. Viewer/report/hash/metadata selalu read-only terhadap evidence; jangan
    commit binary tool eksternal (exiftool opsional sistem, pdf.js via chunk
    build). Export/download adalah satu-satunya jalur tulis dan hanya ke
    direktori host yang dipilih user lewat dialog, dengan validasi path dan
    konfirmasi overwrite.
11. Context menu select-all selalu scoped ke section klik kanan; jangan
    pernah menyeleksi lintas section. "See in Main" hanya mengubah panel saat
    dipilih eksplisit dari menu (bukan klik biasa).

## 10. Langkah berikutnya (riwayat checklist M3)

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
