"""The stick's image (mejora 14, docs/nucleo.md): a GPT disk (UEFI 2.10, 5.3) with three partitions.

1. HELIX-BOOT, an EFI system partition: the loader and the boot files (a FAT image made apart).
2. HELIX-DISK: the helixfs disk, byte for byte the one QEMU boots (kernel/out/disk.img).
3. HELIX-RESULTS: where Hélix writes what it said (log.rs), read back by kernel/real.sh: a FAT
   image made apart (Windows mounts it), with one file whose first line says where it is.

Each partition starts on a MiB, and is as large as what it holds. The same code makes the stick of kernel/m14.sh in QEMU and the
image kernel/real.sh writes onto the real stick.

    python3 stick.py OUT --boot FAT_IMAGE_OR_MIB --disk DISK_IMAGE (--results FAT_IMAGE | --results-mib N)
"""

import argparse
import os
import struct
import uuid
import zlib

SECTOR = 512
MIB = 1 << 20
ENTRIES = 128
ENTRY_SIZE = 128

ESP = uuid.UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
# Hélix's own partition types, chosen once for these partitions.
HELIX_DISK = uuid.UUID("6d0f1c3e-9a43-4d55-8a6b-2f0e5b8c7d01")
HELIX_RESULTS = uuid.UUID("6d0f1c3e-9a43-4d55-8a6b-2f0e5b8c7d02")


def entry(kind, first, last, name):
    return struct.pack(
        "<16s16sQQQ72s",
        kind.bytes_le,
        uuid.uuid4().bytes_le,
        first,
        last,
        0,
        name.encode("utf-16-le").ljust(72, b"\0"),
    )


def header(current, backup, entries_at, last_usable, disk_guid, table_crc):
    fields = [b"EFI PART", 0x00010000, 92, 0, 0, current, backup, 34, last_usable, disk_guid.bytes_le,
              entries_at, ENTRIES, ENTRY_SIZE, table_crc]
    raw = struct.pack("<8sIIIIQQQQ16sQIII", *fields)
    crc = zlib.crc32(raw)
    fields[3] = crc
    return struct.pack("<8sIIIIQQQQ16sQIII", *fields).ljust(SECTOR, b"\0")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("out")
    p.add_argument("--boot", required=True, help="a FAT image, or a size in MiB for an empty one")
    p.add_argument("--disk", required=True)
    p.add_argument("--results", help="a FAT image for the third partition")
    p.add_argument("--results-mib", type=int, default=16, help="else, an empty one of this size")
    p.add_argument("--total", type=int, help="the real stick's size in bytes: then OUT ends with the "
                   "last partition, and OUT.tail is its last 33 blocks (the GPT's backup), to be written there")
    a = p.parse_args()

    boot_bytes = int(a.boot) * MIB if a.boot.isdigit() else os.path.getsize(a.boot)
    results_bytes = os.path.getsize(a.results) if a.results else a.results_mib * MIB
    sizes = [boot_bytes, os.path.getsize(a.disk), results_bytes]
    starts, at = [], MIB
    for size in sizes:
        starts.append(at)
        at += -(-size // MIB) * MIB
    image = at
    total = a.total // SECTOR * SECTOR if a.total else at + MIB  # room for the backup table at the end
    if total < image + 33 * SECTOR:
        raise SystemExit(f"stick: {total} bytes is too small for {image} bytes and the GPT's backup")
    sectors = total // SECTOR
    kinds = [(ESP, "HELIX-BOOT"), (HELIX_DISK, "HELIX-DISK"), (HELIX_RESULTS, "HELIX-RESULTS")]
    # Each partition as large as what it holds, to a sector: the disk's is the image, byte for byte.
    table = b"".join(
        entry(kind, start // SECTOR, (start + -(-size // SECTOR) * SECTOR) // SECTOR - 1, name)
        for (kind, name), start, size in zip(kinds, starts, sizes)
    ).ljust(ENTRIES * ENTRY_SIZE, b"\0")
    table_crc = zlib.crc32(table)
    disk_guid = uuid.uuid4()
    last_usable = sectors - 34
    backup = table + header(sectors - 1, 1, sectors - 33, last_usable, disk_guid, table_crc)

    with open(a.out, "wb") as f:
        f.truncate(image if a.total else total)
        # The protective MBR: one partition of type EEh over the whole disk.
        mbr = bytearray(SECTOR)
        mbr[446:462] = struct.pack("<BBBBBBBBII", 0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, min(sectors - 1, 0xFFFFFFFF))
        mbr[510:512] = b"\x55\xaa"
        f.write(mbr)
        f.write(header(1, sectors - 1, 2, last_usable, disk_guid, table_crc))
        f.write(table)
        if not a.total:
            f.seek((sectors - 33) * SECTOR)
            f.write(backup)
        for path, start in zip([None if a.boot.isdigit() else a.boot, a.disk, a.results], starts):
            if path is None:
                continue
            f.seek(start)
            with open(path, "rb") as src:
                while chunk := src.read(4 * MIB):
                    f.write(chunk)
    if a.total:
        with open(a.out + ".tail", "wb") as f:
            f.write(backup)
        print(f"stick: the GPT's backup in {a.out}.tail, for byte {(sectors - 33) * SECTOR} of the stick")
    for (kind, name), start, size in zip(kinds, starts, sizes):
        print(f"stick: {name} at {start // MIB} MiB, {size} bytes")


if __name__ == "__main__":
    main()
