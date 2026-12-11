#!/usr/bin/env python3
"""docs/nucleo.md, N20 and N21: an installed disk's slots, changed on the host for a test, as the
loader would then find them. The state is sector 2 of the boot partition in kernel/slots-protocol.rs's
second format (HXSLOTS2), its CRC-32 the IEEE one (zlib's); each slot's kernel is a file of the boot
partition made whole at installing, in the run of sectors the state names.

  n20-slot.py IMAGE --kernel A|B FILE
      FILE becomes slot A's (or B's) kernel: written in its room, the old bytes after it zeroed, and its
      length in the state.
  n20-slot.py IMAGE --show
      the state, in helix-install --check's words.
"""
import struct
import sys
import zlib

SECTOR = 512
STATE_SECTOR = 2
MAGIC = b"HXSLOTS2"
# The EFI system partition's type, as GPT keeps it (mixed-endian).
ESP_TYPE = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")


def esp_first(f):
    """The boot partition's first sector, from the GPT."""
    f.seek(SECTOR)
    header = f.read(SECTOR)
    if header[:8] != b"EFI PART":
        raise SystemExit("n20-slot: no GPT on the image")
    entries, count, size = struct.unpack_from("<QII", header, 72)
    f.seek(entries * SECTOR)
    table = f.read(count * size)
    for i in range(count):
        e = table[i * size:(i + 1) * size]
        if e[:16] == ESP_TYPE:
            return struct.unpack_from("<Q", e, 32)[0]
    raise SystemExit("n20-slot: no boot partition in the GPT")


def read_state(f, esp):
    f.seek((esp + STATE_SECTOR) * SECTOR)
    b = bytearray(f.read(SECTOR))
    if b[:8] != MAGIC:
        raise SystemExit("n20-slot: the boot partition has no state of the second format")
    if struct.unpack_from("<I", b, 508)[0] != zlib.crc32(bytes(b[:508])):
        raise SystemExit("n20-slot: the state's CRC-32 is wrong")
    return b


def write_state(f, esp, b):
    struct.pack_into("<I", b, 508, zlib.crc32(bytes(b[:508])))
    f.seek((esp + STATE_SECTOR) * SECTOR)
    f.write(bytes(b))


def kernel_of(b, i):
    """(first sector in the boot partition, sectors of room, bytes) of slot i's kernel."""
    return struct.unpack_from("<QQQ", b, 32 + i * 24)


def letter(v):
    return {0: "A", 1: "B"}.get(v, "-")


def show(b):
    versions = struct.unpack_from("<QQ", b, 16)
    well = struct.unpack_from("<QQ", b, 80)
    return (f"boot {letter(b[8])} good {letter(b[9])} tries {b[13]} {b[14]} versions {versions[0]} {versions[1]} "
            f"last {b[10]} from {letter(b[11])} well {well[0]} {well[1]} rescued {letter(b[12])}")


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    image = argv[1]
    with open(image, "r+b") as f:
        esp = esp_first(f)
        b = read_state(f, esp)
        if argv[2] == "--show":
            print(show(b))
            return 0
        if argv[2] != "--kernel" or len(argv) != 5 or argv[3] not in ("A", "B"):
            print(__doc__)
            return 2
        i = "AB".index(argv[3])
        data = open(argv[4], "rb").read()
        first, sectors, old = kernel_of(b, i)
        if len(data) > sectors * SECTOR:
            raise SystemExit(f"n20-slot: {argv[4]} ({len(data)} bytes) does not fit slot {argv[3]}'s room")
        f.seek((esp + first) * SECTOR)
        f.write(data)
        if old > len(data):
            f.write(bytes(old - len(data)))
        struct.pack_into("<Q", b, 48 + i * 24, len(data))
        write_state(f, esp, b)
        print(f"n20-slot: slot {argv[3]}'s kernel is now {argv[4]} ({len(data)} bytes); the state: {show(b)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
