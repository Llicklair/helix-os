#!/usr/bin/env python3
"""docs/nucleo.md, N14.8: a file of a data volume, read by the host after a boot, with
helixfs.py's own check (nothing of the file server's), standard library only.

    n14-read.py IMAGE PATH [--size]
    n14-read.py IMAGE --note HOME

IMAGE is a helixfs data volume, or a whole disk with a GPT (out/helix.img, N14.1): then each
partition is tried, and the one that is helixfs and has PATH gives it. Prints its content (with --size, only how many bytes it has), or
says why not (exit 1).

With --note, the desktop's quick note of the person whose home is HOME (/marta): where the desktop
keeps it, which is its own tree of files (HOME/.config/helix-desktop/vfs.local.json, the
Documentos/Nota rápida.txt of ui/shell.js's QUICK_NOTE), or that file in the home if it is there.
"""
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import helixfs  # noqa: E402

SECTOR = 512


def partitions(disk):
    """(first byte, bytes) of each partition of a GPT, or [] if there is none."""
    if disk[SECTOR:SECTOR + 8] != b"EFI PART":
        return []
    entries_lba, count, size = struct.unpack_from("<QII", disk, SECTOR + 72)
    out = []
    for i in range(count):
        e = disk[entries_lba * SECTOR + i * size:entries_lba * SECTOR + (i + 1) * size]
        if e[:16] == bytes(16):
            continue
        first, last = struct.unpack_from("<QQ", e, 32)
        out.append((first * SECTOR, (last - first + 1) * SECTOR))
    return out


def read(img, path):
    place = helixfs.check(img)["where"].get(path)
    if place is None:
        return None
    _, first_block, size = place
    return img[first_block * helixfs.BLOCK:first_block * helixfs.BLOCK + size]


def note(image, home):
    """The quick note's text, as `main` finds files; None if it is nowhere."""
    import io
    import json
    out = io.StringIO()
    real = f"{home}/Documentos/Nota rápida.txt"
    old, sys.stdout = sys.stdout, out
    try:
        if main(image, real) == 0:
            return out.getvalue()
        out.seek(0)
        out.truncate()
        if main(image, f"{home}/.config/helix-desktop/vfs.local.json") != 0:
            return None
    finally:
        sys.stdout = old
    tree = json.loads(out.getvalue()).get("tree", {})
    return tree.get("Documentos", {}).get("Nota rápida.txt")


def main(image, path, size=False):
    disk = open(image, "rb").read()
    volumes = [disk[a:a + n] for a, n in partitions(disk)] or [disk]
    for v in volumes:
        try:
            content = read(v, path)
        except helixfs.Bad:
            continue
        if content is not None:
            sys.stdout.write(f"{len(content)}\n" if size else content.decode("utf-8", "replace"))
            return 0
    print(f"n14-read: {path} is in no helixfs volume of {image}")
    return 1


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[2] == "--note":
        found = note(sys.argv[1], sys.argv[3])
        print(found if found is not None else f"n14-read: no quick note for {sys.argv[3]}")
        sys.exit(0 if found is not None else 1)
    if len(sys.argv) not in (3, 4) or (len(sys.argv) == 4 and sys.argv[3] != "--size"):
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], len(sys.argv) == 4))
