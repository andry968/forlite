# forlite — Autopsy remake yang ringan

Ganti Autopsy legacy: buka image bukti, langsung lihat isinya, tanpa JVM,
tanpa Solr, tanpa langkah "Add Host".

Status: **M0 (spike) selesai** — CLI inti sudah bisa membuka image, mengenali
partisi, mengindeks ext4, membaca file, dan scan keyword native.

## Angka M0 (diukur di mesin ini)

| Operasi | Hasil |
|---|---|
| Index ext4 60.054 entry (60k file) | **314 ms** — 191k entry/s |
| Index ext4 2.011 entry | 13–18 ms |
| Scan 2 GB, 4 pola, 12 thread | **373 ms** — 5.5 GB/s (memory-backed, /tmp tmpfs) |
| Scan 2 GB, 1 thread | 486 ms — 4.2 GB/s |
| `cat` (buka case + query + icat) | ~7 ms per pemanggilan, termasuk startup proses |
| DB untuk 60k entry | 12 MB (≈100 MB untuk 500k entry) |

Ekstrapolasi untuk 40–50 GB: index ext4 ≈ 3–10 detik (I/O bound), raw scan
≈ 25–100 detik di SSD (≈5 menit di HDD). Memory-backed, angka scan di atas
adalah batas atas; di disk riil yang membatasi adalah bandwidth disk.

## Yang sudah jalan

- **Format**: raw/`.img`/`.dd` (native), E01/VMDK/qcow2/VHDX (didukung Sleuth
  Kit untuk indexing; reader native menyusul)
- **Partisi**: MBR + GPT, termasuk multi-partisi di satu image
- **Filesystem**: ext2/3/4 (label + UUID dibaca dari superblock),
  NTFS/FAT/XFS/Btrfs/squashfs/LUKS/LVM2 dikenali (index NTFS/FAT lewat TSK)
- **Case**: satu file SQLite (`case.db`), bisa banyak source
- **Indexer**: `fls -r -m /` → SQLite dalam satu transaksi, termasuk file
  terhapus dan nama yang mengandung `|`
- **Baca file**: `icat` (termasuk file terhapus)
- **Search nama**: substring di path
- **Raw grep**: Aho-Corasick + pread paralel, tanpa proses eksternal,
  aman melewati batas chunk

## Pakai

```bash
cargo build --release
BIN=./target/release/forlite
export FORLITE_CASE=/tmp/case.db     # atau --case <path>

$BIN add disk.ext4                    # tambah source + index
$BIN info                             # ringkasan case
$BIN ls --path /root                  # daftar isi direktori
$BIN ls --path /etc --deleted         # hanya file terhapus
$BIN cat /root/flag.txt               # cetak isi file
$BIN find flag                        # cari nama/path
$BIN grep --ctf                       # scan seluruh image: flag{, CTF{, HTB{...
$BIN grep "password" --max 20         # pola literal apa pun
$BIN add image2.vmdk                  # source kedua di case yang sama
```

Fixture uji (butuh `e2fsprogs`):

```bash
python3 scripts/mkfixture.py disk.ext4 /tmp/parts   # bikin mbr_disk.img + gpt_disk.img
```

## Struktur

```
crates/forcore/   image, partition (MBR/GPT), fsprobe, db (SQLite),
                  index (TSK bridge), scan (Aho-Corasick)
crates/forcli/    binary `forlite`
scripts/          generator fixture
```

Rencana lengkap ada di `docs/` — M1: reader native VDI/VMDK + web UI
(axum + React), M2: LVM/squashfs/cpio, text→FTS5, timeline, tag;
M3: LUKS, triage CTF, report.
