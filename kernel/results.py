"""The results file on a stick's image (mejora 14, P2): where it is, and what Hélix wrote in it.

    python3 results.py third STICK.img            the third partition's first byte and its end
    python3 results.py where STICK.img            the file's byte offset and capacity, and the
                                                  SHA-256 of the image but for the file
    python3 results.py read STICK.img OUT.log     what Hélix wrote (the bytes its first line counts)
    python3 results.py same OUT.log SERIAL.log    whether those bytes are, in order, ones the serial
                                                  port got, and end with the verdict

The third GPT partition (kernel/stick.py) holds a FAT (kernel/results-image.sh) whose one file
starts with the line "HELIX-RESULTS 1 CAPACITY", after which `xhci` writes the log and puts how
much of it there is in that line: "HELIX-RESULTS 1 CAPACITY USED".
"""

import hashlib
import struct
import sys

SECTOR = 512
MAGIC = b"HELIX-RESULTS 1 "


def third_partition(f):
    f.seek(2 * SECTOR + 2 * 128)
    entry = f.read(128)
    first, last = struct.unpack("<QQ", entry[32:48])
    return first * SECTOR, (last + 1) * SECTOR


def where(path):
    with open(path, "rb") as f:
        start, end = third_partition(f)
        f.seek(start)
        part = f.read(end - start)
    for at in range(0, len(part), SECTOR):
        if part[at:at + len(MAGIC)] == MAGIC:
            fields = part[at:at + SECTOR].split(b"\n")[0].split()
            return start + at, int(fields[2])
    raise SystemExit(f"{path}: no results file on the third partition")


def outside(path, offset, capacity):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        h.update(f.read(offset))
        f.seek(offset + SECTOR + capacity)
        while chunk := f.read(1 << 22):
            h.update(chunk)
    return h.hexdigest()


def main():
    what = sys.argv[1]
    if what == "third":
        with open(sys.argv[2], "rb") as f:
            print(*third_partition(f))
    elif what == "where":
        offset, capacity = where(sys.argv[2])
        print(offset, capacity, outside(sys.argv[2], offset, capacity))
    elif what == "read":
        offset, capacity = where(sys.argv[2])
        with open(sys.argv[2], "rb") as f:
            f.seek(offset)
            line = f.read(SECTOR).split(b"\n")[0].split()
            used = int(line[3]) if len(line) > 3 else 0
            data = f.read(min(used, capacity))
        open(sys.argv[3], "wb").write(data)
        print(len(data))
    elif what == "same":
        saved = open(sys.argv[2], "rb").read().replace(b"\r", b"")
        serial = open(sys.argv[3], "rb").read().replace(b"\r", b"")
        if not saved:
            raise SystemExit("nothing saved")
        if saved not in serial:
            raise SystemExit("what was saved is not, as it is, what the serial port got")
        last = saved.rstrip(b"\n").split(b"\n")[-1]
        if last not in (b"HELIX-KERNEL: PASS", b"HELIX-KERNEL: FAIL"):
            raise SystemExit(f"what was saved does not end with the verdict: {last[:80]!r}")
        lines = [ln for ln in saved.split(b"\n") if ln.startswith(b"HELIX-")]
        print(f"{len(saved)} bytes, {len(lines)} lines HELIX- (the screen's), the same as the serial port's")
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
