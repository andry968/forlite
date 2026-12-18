# forlite — Autopsy remake yang ringan

Ganti Autopsy legacy: buka image bukti, langsung lihat isinya, tanpa JVM,
tanpa Solr, tanpa langkah "Add Host".

Status: **M1 selesai** — CLI inti + reader native VDI/VMDK + server web lokal
(axum + React) untuk browse, preview text/hex, search nama, dan raw grep.

## Angka M0/M1 (diukur di mesin ini)

| Operasi | Hasil |
|---|---|
| Index ext4 60.054 entry (60k file) | **314 ms** — 191k entry/s |
| Index ext4 2.011 entry | 12–20 ms |
| Scan 2 GB, 4 pola, 12 thread | **373 ms** — 5.5 GB/s (memory-backed, /tmp tmpfs) |
| Scan 2 GB, 1 thread | 486 ms — 4.2 GB/s |
| `cat` (buka case + query + icat) | ~7 ms per pemanggilan, termasuk startup proses |
| DB untuk 60k entry | 12 MB (≈100 MB untuk 500k entry) |
| VDI 19 MB (virtual 1 GB) → cache sparse + ext4 index | 327 ms + 12 ms |
| VMDK sparse 13 MB (virtual 1 GB) → cache sparse + ext4 index | 324 ms + 13 ms |
| Preview 256 KB via web API (icat → base64 JSON) | puluhan ms |

Ekstrapolasi untuk 40–50 GB: index ext4 ≈ 3–10 detik (I/O bound), raw scan
≈ 25–100 detik di SSD (≈5 menit di HDD). Memory-backed, angka scan di atas
adalah batas atas; di disk riil yang membatasi adalah bandwidth disk.

## Yang sudah jalan

- **Format**: raw/`.img`/`.dd` (native), **VDI** (dynamic/static, native),
  **VMDK** (monolithicSparse tanpa kompresi, descriptor multi-extent FLAT/
  SPARSE/ZERO, native), E01/qcow2/VHDX (lewat Sleuth Kit untuk indexing)
- **Partisi**: MBR + GPT, termasuk multi-partisi di satu image
- **Filesystem**: ext2/3/4 (label + UUID dibaca dari superblock),
  NTFS/FAT/XFS/Btrfs/squashfs/LUKS/LVM2 dikenali (index NTFS/FAT lewat TSK)
- **Case**: satu file SQLite (`case.db`), bisa banyak source
- **Indexer**: `fls -r -m /` → SQLite dalam satu transaksi, termasuk file
  terhapus dan nama yang mengandung `|`
- **Baca file**: `icat` (termasuk file terhapus)
- **Search nama**: substring di path, bisa lintas source dalam satu case
- **Raw grep**: Aho-Corasick + pread paralel, tanpa proses eksternal,
  aman melewati batas chunk
- **Web UI** (`forlite-server`): sidebar source, browse direktori lazy,
  preview text/hex, pencarian nama lintas source, raw grep, SSE untuk
  refresh otomatis, SPA tertanam di binary server

### Catatan reader native

VDI dan VMDK dibaca langsung oleh Rust (`vdi.rs`, `vmdk.rs`, teruji
byte-for-byte terhadap raw hasil `qemu-img convert`). Karena `fls`/`icat`
belum mengerti VDI, saat `add` forlite menulis **cache raw sparse** di
sebelah case (`.case.cache/`) — hanya blok teralokasi yang ditulis, jadi
untuk VDI 19 MB cache-nya tidak penuh 1 GB di disk. Reader ext4 native
(M2) akan menghapus kebutuhan cache ini.

Belum didukung reader native: VMDK terkompresi/streamOptimized, snapshot
berantai, qcow2/VHDX (masih lewat Sleuth Kit).

## Pakai

### CLI

```bash
cargo build --release
BIN=./target/release/forlite
export FORLITE_CASE=/tmp/case.db     # atau --case <path>

$BIN add disk.ext4                    # tambah source + index
$BIN add disk.vdi                     # VDI dynamic/static, native reader
$BIN add disk.vmdk                    # VMDK sparse / descriptor
$BIN info                             # ringkasan case
$BIN ls --path /root                  # daftar isi direktori
$BIN ls --path /etc --deleted         # hanya file terhapus
$BIN cat /root/flag.txt               # cetak isi file
$BIN find flag                        # cari nama/path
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
  `/api/search`, `/api/grep` (POST), `/api/events` (SSE).
- Mode dev frontend: `npm run dev` (port 5173, proxy `/api` ke 8765).

### Fixture uji

```bash
python3 scripts/mkfixture.py disk.ext4 /tmp/parts   # bikin mbr_disk.img + gpt_disk.img
qemu-img convert -O vdi disk.ext4 disk.vdi          # fixture VDI
qemu-img convert -O vmdk -o subformat=monolithicSparse disk.ext4 disk.vmdk
# uji reader native byte-for-byte:
cargo test --release
```

## Struktur

```
crates/forcore/   image, vdi, vmdk, cache, partition (MBR/GPT), fsprobe,
                  db (SQLite), index (TSK bridge), ops, scan (Aho-Corasick)
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + SPA tertanam)
web/              React + Vite + TypeScript SPA (dark theme)
scripts/          generator fixture
```

Rencana lengkap: M2 reader ext4 native (hapus cache + `icat` per-file),
LVM/squashfs/cpio, text→FTS5, timeline, tag; M3: LUKS, triage CTF, report.
