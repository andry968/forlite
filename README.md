# forlite — Autopsy remake yang ringan

Ganti Autopsy legacy: buka image bukti, langsung lihat isinya, tanpa JVM,
tanpa Solr, tanpa langkah "Add Host".

Status: **M2 selesai** — reader filesystem native (ext2/3/4, squashfs, cpio),
LVM2, indeks teks FTS5 lintas source, timeline, dan tag; plus semua fitur M1
(CLI, reader native VDI/VMDK, server web lokal axum + React).

## Angka M0/M1/M2 (diukur di mesin ini, build release)

| Operasi | Hasil |
|---|---|
| Index ext4 60.054 entry (60k file) | **314 ms** — 191k entry/s (M0, TSK) |
| Index ext4 2.011 entry — native (M2) | **9 ms** — 223k entry/s (+ FTS 12 ms) |
| Index ext4 2.011 entry — lewat TSK (M1) | 12–20 ms |
| VDI 19 MB (virtual 1 GB) berisi ext4 → index native, **tanpa cache raw** | **26 ms** total (index 9 ms + FTS 12 ms); sebelumnya 327 ms + cache |
| VMDK sparse 13 MB (virtual 1 GB) berisi ext4 → index native | **~26 ms** total, tanpa cache |
| Index squashfs zstd 306 entry (303 file, multi-block + 280 file) | **5 ms** + FTS 9 ms |
| `cat` file (buka case + query + baca native) | **~2 ms** per pemanggilan, termasuk startup proses |
| Cari isi FTS5 (`search`) | **13–15 ms** per pemanggilan (± 2.6k dokumen teks) |
| `timeline --limit 500` | **10 ms** per pemanggilan |
| Scan 2 GB, 4 pola, 12 thread | **373 ms** — 5.5 GB/s (memory-backed, /tmp tmpfs) |
| DB untuk 60k entry | 12 MB (≈100 MB untuk 500k entry) |
| Binary release `forlite` / `forlite-server` | 4.5 MB / 5.6 MB |

Ekstrapolasi untuk 40–50 GB: index ext4 ≈ 3–10 detik (I/O bound), raw scan
≈ 25–100 detik di SSD (≈5 menit di HDD). Memory-backed, angka scan di atas
adalah batas atas; di disk riil yang membatasi adalah bandwidth disk.

## Yang sudah jalan

- **Format**: raw/`.img`/`.dd` (native), **VDI** (dynamic/static, native),
  **VMDK** (monolithicSparse tanpa kompresi, descriptor multi-extent FLAT/
  SPARSE/ZERO, native), E01/qcow2/VHDX (lewat Sleuth Kit untuk indexing)
- **Partisi**: MBR + GPT, termasuk multi-partisi di satu image
- **LVM2** (single PV): metadata VG di-parse oleh Rust, tiap logical volume
  jadi volume sendiri (extent linear/striped 1 PV dipetakan ke segmen `View`)
- **Filesystem native**: ext2/3/4 (extent tree, indirect block, symlink cepat,
  file terhapus dari slack dirent), **squashfs 4.0** (gzip/zlib, xz, lz4, zstd;
  inode basic/extended, fragmen, tabel id, symlink), **cpio newc** (mentah
  maupun terkompresi gzip/xz/zstd — initramfs); NTFS/FAT/XFS/Btrfs dikenali
  (index NTFS/FAT lewat TSK)
- **Case**: satu file SQLite mode WAL (`case.db`), bisa banyak source;
  semua source di satu case ikut pencarian global
- **Indexer**: listing satu transaksi ke SQLite; ext4/squashfs/cpio memakai
  reader native (termasuk file terhapus), NTFS/FAT lewat `fls -r -m /`
- **FTS5 isi file**: saat `add`, file teks (`size <= 8 MB`, head 256 KB,
  tanpa NUL, ≥90% printable) otomatis diekstrak ke tabel `node_fts`;
  pencarian frasa/AND aman dengan snippet highlight, lintas source/volume
- **Timeline**: daftar file berdasarkan mtime lintas source, filter rentang
  waktu (unix epoch atau `YYYY-MM-DD [HH:MM:SS]` UTC), file terhapus, direktori
- **Tag**: label bukti per file (UNIQUE per node+label), bisa difilter per label
- **Baca file**: native untuk ext4/squashfs/cpio/LVM, `icat` untuk NTFS/FAT;
  VDI/VMDK dengan ext4/squashfs/cpio **tidak membuat cache raw sama sekali**
- **Search nama**: substring di path, bisa lintas source dalam satu case
- **Raw grep**: Aho-Corasick + pread paralel, tanpa proses eksternal,
  aman melewati batas chunk
- **Web UI** (`forlite-server`): sidebar source, browse direktori lazy,
  preview text/hex, cari nama/isi (FTS5), panel Timeline dan Tags, tambah/hapus
  tag di panel preview, raw grep, SSE untuk refresh otomatis, SPA tertanam di
  binary server

### Catatan reader native

VDI dan VMDK dibaca langsung oleh Rust (`vdi.rs`, `vmdk.rs`, teruji
byte-for-byte terhadap raw hasil `qemu-img convert`). Semua reader filesystem
native M2 membaca lewat abstraksi `View` (window linear di atas `Image` atau
peta segmen LVM), jadi VDI/VMDK/raw/LVM memakai jalur yang sama tanpa
konversi seluruh image. Cache raw sparse (`.case.cache/`) hanya dibuat untuk
source non-raw yang perlu `fls`/`icat` (NTFS/FAT lewat TSK).

Belum didukung reader native: VMDK terkompresi/streamOptimized, snapshot
berantai, qcow2/VHDX (masih lewat Sleuth Kit), LVM multi-PV, thin pool/
snapshot/RAID LVM.

## Pakai

### CLI

```bash
cargo build --release
BIN=./target/release/forlite
export FORLITE_CASE=/tmp/case.db     # atau --case <path>

$BIN add disk.ext4                    # tambah source + index + indeks teks FTS5
$BIN add disk.vdi                     # VDI dynamic/static, native reader
$BIN add disk.vmdk                    # VMDK sparse / descriptor
$BIN add root.sqfs                    # squashfs (gzip/xz/lz4/zstd)
$BIN add initramfs.cpio.gz            # cpio newc mentah/gzip/xz/zstd
$BIN add lvm.img                      # LVM2 single-PV: tiap LV jadi volume
$BIN info                             # ringkasan case
$BIN ls --path /root                  # daftar isi direktori
$BIN ls --path /etc --deleted         # hanya file terhapus
$BIN cat /root/flag.txt               # cetak isi file (native, tanpa icat)
$BIN find flag                        # cari nama/path
$BIN search flag                      # cari isi teks (FTS5, lintas source)
$BIN search nested --source 2         # batasi satu source
$BIN timeline --from "2026-12-18" --to "2026-12-19" --deleted --dirs
$BIN timeline --limit 500
$BIN tag /root/flag.txt bukti         # beri tag
$BIN tag /root/flag.txt bukti --remove
$BIN tags                             # daftar semua tag
$BIN tags bukti                       # tag dengan label tertentu
$BIN grep --ctf                       # scan seluruh image: flag{, CTF{, HTB{...
$BIN grep "password" --max 20         # pola literal apa pun
$BIN add image2.vmdk                  # source kedua di case yang sama
```

### Web UI (localhost)

```bash
# sekali saja: build frontend (butuh Node 20+)
cd web && npm install && npm run build && cd ..

cargo build --release
./target/release/forlite-server --case /tmp/case.db
# -> buka http://127.0.0.1:8765/?token=<acak>
```

- Bind hanya ke `127.0.0.1`. Semua `/api/*` butuh token sesi
  (`x-forlite-token` atau `?token=` untuk EventSource), jadi halaman web
  lain di browser tidak bisa membaca evidence lewat localhost.
- `--no-open` untuk tidak membuka browser otomatis, `--port`, `--token`,
  `--case` (atau `FORLITE_CASE`).
- Frontend di-build ke `web/dist` lalu **disematkan ke binary**
  `forlite-server` oleh `build.rs`; server bisa dijalankan dari direktori
  mana pun. Kalau `web/dist` belum ada saat `cargo build`, server berisi
  halaman placeholder.
- Endpoint: `/api/state`, `/api/sources` (POST), `/api/dir`, `/api/content`,
  `/api/search`, `/api/search-content`, `/api/timeline`, `/api/tags` (GET/POST),
  `/api/tags/{id}` (DELETE), `/api/grep` (POST), `/api/events` (SSE).
- Di UI: centang **isi** di kotak cari untuk mencari isi file (FTS5); tombol
  **Timeline** dan **Tags** di kanan atas; tag bisa ditambah/hapus di panel
  preview file.
- Mode dev frontend: `npm run dev` (port 5173, proxy `/api` ke 8765).

### Fixture uji

```bash
python3 scripts/mkfixture.py disk.ext4 /tmp/parts   # bikin mbr_disk.img + gpt_disk.img
qemu-img convert -O vdi disk.ext4 disk.vdi          # fixture VDI
qemu-img convert -O vmdk -o subformat=monolithicSparse disk.ext4 disk.vmdk
mksquashfs src tree.sqfs -comp zstd                  # fixture squashfs
(cd src && find . | cpio -o -H newc | gzip) > initramfs.cpio.gz
# uji reader native + M2 (ext4/squashfs/cpio/LVM/FTS/timeline/tag):
cargo test --release
```

Test M2 (`crates/forcore/tests/m2_native.rs`) membuat fixture sendiri dengan
`mkfs.ext4`, `debugfs`, `mksquashfs`, `cpio`, dan image LVM2 sintetis; kalau
tool sistem tidak tersedia test di-skip.

## Struktur

```
crates/forcore/   image, vdi, vmdk, cache, partition (MBR/GPT), fsprobe,
                  view (window linear), ext4, squashfs, cpio, compress, lvm,
                  textindex (FTS5), db (SQLite schema v3), index, ops,
                  scan (Aho-Corasick)
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + SPA tertanam)
web/              React + Vite + TypeScript SPA (dark theme)
scripts/          generator fixture
```

Rencana: M3 — LUKS, triage CTF, report.
