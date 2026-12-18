#!/usr/bin/env python3
"""Bangun fixture image untuk menguji deteksi partisi MBR/GPT.

Pakai: python3 scripts/mkfixture.py <ext4.img> <out_dir>
Menghasilkan mbr_disk.img dan gpt_disk.img yang masing-masing membungkus
ext4.img pada offset 1 MiB.
"""
import os
import struct
import sys
import uuid

SECTOR = 512
OFFSET = 1 << 20  # 1 MiB, 2048 sektor
START_LBA = OFFSET // SECTOR


def build_mbr(part_sectors: int) -> bytes:
    mbr = bytearray(SECTOR)
    # entry pertama di 0x1BE: status=0, type=0x83 (linux), start lba, sectors
    off = 0x1BE
    struct.pack_into("<B3sB3sII", mbr, off, 0x00, b"\x00\x00\x00", 0x83, b"\x00\x00\x00",
                     START_LBA, part_sectors)
    mbr[510] = 0x55
    mbr[511] = 0xAA
    return bytes(mbr)


def build_gpt(part_sectors: int, total_sectors: int) -> bytes:
    lba1 = bytearray(SECTOR)
    lba1[0:8] = b"EFI PART"
    struct.pack_into("<I", lba1, 0x08, 0x00010000)  # revision
    struct.pack_into("<I", lba1, 0x0C, 92)          # header size
    struct.pack_into("<Q", lba1, 0x18, 1)           # current LBA
    struct.pack_into("<Q", lba1, 0x20, total_sectors - 1)  # backup LBA
    struct.pack_into("<Q", lba1, 0x28, 34)          # first usable
    struct.pack_into("<Q", lba1, 0x30, total_sectors - 34)  # last usable
    lba1[0x38:0x48] = uuid.UUID("12345678-1234-5678-1234-567812345678").bytes_le
    struct.pack_into("<Q", lba1, 0x48, 2)           # entry array LBA
    struct.pack_into("<I", lba1, 0x50, 128)         # number of entries
    struct.pack_into("<I", lba1, 0x54, 128)         # size of entry
    lba1[510] = 0x55
    lba1[511] = 0xAA

    entries = bytearray(128 * 128)
    entries[0:16] = uuid.UUID("0fc63daf-8483-4772-8e79-3d69d8477de4").bytes_le  # linux fs
    entries[16:32] = uuid.UUID("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").bytes_le
    last_lba = START_LBA + part_sectors - 1
    struct.pack_into("<Q", entries, 0x20, START_LBA)
    struct.pack_into("<Q", entries, 0x28, last_lba)
    name = "CTF DATA".encode("utf-16le")
    entries[0x38:0x38 + len(name)] = name

    # protective MBR
    mbr = bytearray(SECTOR)
    struct.pack_into("<B3sB3sII", mbr, 0x1BE, 0x00, b"\x00\x00\x00", 0xEE, b"\x00\x00\x00", 1,
                     min(total_sectors - 1, 0xFFFFFFFF))
    mbr[510] = 0x55
    mbr[511] = 0xAA

    return bytes(mbr) + bytes(lba1) + bytes(entries)


def main() -> None:
    if len(sys.argv) != 3:
        print(__doc__)
        sys.exit(1)
    src, out_dir = sys.argv[1], sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)
    with open(src, "rb") as f:
        data = f.read()
    part_sectors = len(data) // SECTOR
    total_sectors = (OFFSET + len(data) + SECTOR - 1) // SECTOR + 34

    for name, head in (("mbr_disk.img", build_mbr(part_sectors)),
                       ("gpt_disk.img", build_gpt(part_sectors, total_sectors))):
        path = os.path.join(out_dir, name)
        with open(path, "wb") as f:
            f.write(head)
            f.seek(OFFSET)
            f.write(data)
        print(f"wrote {path} ({os.path.getsize(path)} bytes)")


if __name__ == "__main__":
    main()
