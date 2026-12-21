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
13. **Shell UI**: baris paling atas hanya `Forlite · <nama case> · v1.0`.
    Baris kedua: navigasi teks rata kiri (tanpa background button)
    `Main | Overview | Timeline | Artifacts | Annotations | Triage | Report`
    (`Artifacts` ditambahkan M9 untuk daftar email/web; tab `Annotations`
    berisi sub-tab `Tags | Notes`), dan search bar rata kanan. **Grep tidak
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
18. **Urutan roadmap**: **Mx (desktop & UX polish) adalah milestone paling
    akhir**. Milestone M5–M9 lalu M10 (MCP server, opsional) dikerjakan
    berurutan; backlog (format/forensik, artefak opsional, v2) berada di luar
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
  carve.rs        carver signature jpg/png/pdf/zip streaming via View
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
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + SPA tertanam via build.rs)
crates/formcp/    (rencana M10) binary MCP server lokal untuk AI agent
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

## 6. Desain detail (M3–M9)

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

### M10 — MCP server / AI agent bridge (setelah M9, sebelum Mx)

Opsional; tidak memblokir M5–Mx. Tujuan: Forlite bisa dipakai AI agent lewat
Model Context Protocol tanpa melonggarkan aturan keamanan/evidence read-only.

- Server MCP lokal terpisah (mis. `crates/formcp` binary `forlite-mcp`,
  stdio dan/atau HTTP lokal dengan token sesi yang sama); reuse `forcore`/API,
  tidak pernah bind ke non-loopback.
- Tools read-only awal: daftar/buka case yang sudah ada (opt-in), state/
  sources, tree, search nama/isi, timeline, overview, triage, report JSON,
  baca node (text/hex/strings/metadata), tags/notes, daftar artifacts
  (email/web) bila M9 ada.
- Tidak ada tool yang menulis evidence atau membocorkan passphrase/kunci;
  operasi tulis (tambah tag/catatan) opsional + opt-in eksplisit; output
  dibatasi ukuran dan rahasia diredaksi; audit log lokal untuk tool call.
- Resource/prompt MCP untuk ringkasan case + dokumentasi tool; diuji dengan
  MCP client lokal; tetap offline.

### Mx — Desktop & UX polish (M5 lama, milestone paling akhir)

- Tauri wrapper memanggil/menyematkan server lokal + auto-shutdown.
- Manajemen case lengkap: re-index, rename/settings case (hapus source sudah
  ada di sidebar; volume-level belum).
- Saved filter/search, ekspor hasil, multi-tag (catatan analis dipindah ke M9).
- Progress bar indexing sudah ada untuk add/create; event progress untuk scan
  panjang lainnya (triage/export sudah SSE) bila perlu.
- Polish akhir, benchmark ulang, dokumentasi.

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
