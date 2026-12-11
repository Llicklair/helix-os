#!/usr/bin/env python3
"""ampliacion.md, I1: the person, and the host's reading of an installed disk, for kernel/i1.sh and
kernel/i1-host.sh, with the standard library only (and kernel/helixfs.py's own check).

  i1.py person <qmp socket> <serial log> <target disk> [seconds]
      Plays the person by QEMU's QMP. "HELIX-I1: reject N": the target's SHA-256, then
      Ctrl+Alt+H, R and Esc; "HELIX-I1: rejected": the SHA-256 again, which has to be the same
      (I1.1). "HELIX-I1: approve N": Ctrl+Alt+H, A and Esc. "HELIX-I1: screen": a minute later, a
      screenshot (/out/i1-screen.ppm). Until "HELIX-I1: done". Exits with 0 if it got there and the
      disk did not change while nobody approved.
  i1.py disk <disk> <system image> <loader> <user> <uid> <folder>
      Reads an installed disk with this code of its own: the protective MBR, both GPT headers and
      both copies of the entries (their CRC32s), the partitions by their types (N19: the system's
      twice, slots A and B, the image in A); the system's
      partition, byte for byte the image; the ESP and the data partition copied out to <folder>
      (esp.img, data.img), the data volume checked by helixfs.py's own code, with the person's home
      (theirs, 0700) and /.helix's three files. Exits with 0 if all of it is so.
"""
import hashlib
import os
import struct
import sys
import time
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

SECTOR = 512
ESP = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
HELIX_SYSTEM = "F87C865D-E8D9-42E5-9ECA-8CD40ED4F002"
HELIX_DATA = "03DFA575-B7A5-4FE3-9F04-D7D19E241960"


def said(serial):
    try:
        return open(serial, "rb").read().decode("latin-1")
    except OSError:
        return ""


def sha256_of(path, length=None):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        left = length
        while left is None or left > 0:
            chunk = f.read(1 << 20 if left is None else min(1 << 20, left))
            if not chunk:
                break
            h.update(chunk)
            if left is not None:
                left -= len(chunk)
    return h.hexdigest()


def person(qmp, serial, target, seconds=3600):
    from n12 import Qmp  # noqa: E402
    from p1 import press  # noqa: E402

    q = None
    done = set()
    before = None
    unchanged = True
    start = time.time()
    while time.time() - start < seconds:
        text = said(serial)
        if "HELIX-I1: done" in text:
            print(f"[i1] the person did their part ({', '.join(sorted(done)) or 'nothing'})")
            return 0 if unchanged else 1
        for line in text.splitlines():
            line = line.strip()
            at = line.find("HELIX-I1: ")
            if at < 0:
                continue
            what = line[at + len("HELIX-I1: "):]
            if what in done:
                continue
            if what.startswith("reject "):
                done.add(what)
                before = sha256_of(target)
                print(f"[i1] before the person decides, the target's SHA-256: {before}")
                q = q or Qmp(qmp)
                time.sleep(1)
                press(q, "ctrl", "alt", "h")
                for key in ("r", "esc"):
                    press(q, key)
            elif what == "rejected":
                done.add(what)
                after = sha256_of(target)
                unchanged = before is not None and after == before
                print(f"[i1] I1.1: rejected, the target's SHA-256 {after}: {'the same' if unchanged else 'CHANGED'}")
            elif what.startswith("approve "):
                done.add(what)
                q = q or Qmp(qmp)
                time.sleep(1)
                press(q, "ctrl", "alt", "h")
                for key in ("a", "esc"):
                    press(q, key)
            elif what == "screen":
                done.add(what)
                q = q or Qmp(qmp)
                time.sleep(5)
                q.call("screendump", filename="/out/i1-screen.ppm")
                print("[i1] the screen, with the greeter there: /out/i1-screen.ppm")
        time.sleep(1)
    print("[i1] the boot never said it was done")
    return 1


def guid(raw):
    a, b, c = struct.unpack_from("<IHH", raw)
    d = raw[8:16].hex().upper()
    return f"{a:08X}-{b:04X}-{c:04X}-{d[:4]}-{d[4:]}"


def header(sector):
    """A GPT header's fields, if its signature, revision, size and CRC32 are good."""
    if sector[:8] != b"EFI PART" or struct.unpack_from("<I", sector, 8)[0] != 0x00010000:
        return None
    size, crc = struct.unpack_from("<II", sector, 12)
    if not 92 <= size <= 512:
        return None
    if zlib.crc32(sector[:16] + b"\0\0\0\0" + sector[20:size]) != crc:
        return None
    my, alternate, first, last = struct.unpack_from("<QQQQ", sector, 24)
    entries_lba, count, size_of, entries_crc = struct.unpack_from("<QIII", sector, 72)
    return {"my": my, "alternate": alternate, "first": first, "last": last, "guid": sector[56:72],
            "entries": entries_lba, "count": count, "size": size_of, "crc": entries_crc}


def disk(path, system_image, loader, user, uid, folder):
    import helixfs  # noqa: E402

    bad = []
    size = os.path.getsize(path)
    sectors = size // SECTOR
    with open(path, "rb") as f:
        def at(sector, count):
            f.seek(sector * SECTOR)
            return f.read(count * SECTOR)

        mbr = at(0, 1)
        records = [mbr[446 + i * 16:446 + (i + 1) * 16] for i in range(4)]
        if mbr[510:512] != b"\x55\xaa" or not any(r[4] == 0xEE and struct.unpack_from("<I", r, 8)[0] == 1 for r in records):
            bad.append("sector 0 is not a protective MBR")
        primary = header(at(1, 1))
        backup = header(at(sectors - 1, 1))
        if primary is None or backup is None:
            print(f"[i1] the GPT headers: primary {'good' if primary else 'BAD'}, backup {'good' if backup else 'BAD'}")
            return 1
        entries = at(primary["entries"], primary["count"] * primary["size"] // SECTOR)
        copy = at(backup["entries"], backup["count"] * backup["size"] // SECTOR)
        if zlib.crc32(entries) != primary["crc"] or zlib.crc32(copy) != backup["crc"] or entries != copy:
            bad.append("the entries' CRC32s, or the two copies, do not match")
        if (primary["my"], primary["alternate"], backup["my"], backup["alternate"]) != (1, sectors - 1, sectors - 1, 1):
            bad.append("the headers do not point at each other")
        parts = {}
        for i in range(primary["count"]):
            e = entries[i * primary["size"]:(i + 1) * primary["size"]]
            kind = guid(e[:16])
            if e[:16] == b"\0" * 16:
                continue
            first, last = struct.unpack_from("<QQ", e, 32)
            name = e[56:128].decode("utf-16-le").rstrip("\0")
            # N19: the system's type twice, slots A and B; the image is in A, the first.
            parts.setdefault(kind, (first, last - first + 1))
            print(f"[i1] partition {i + 1}: type {kind}, sectors {first} to {last}, {name!r}")
        if set(parts) != {ESP, HELIX_SYSTEM, HELIX_DATA}:
            bad.append(f"the partitions are not the ESP, Hélix's system and Hélix's data: {sorted(parts)}")
            print("[i1] " + "; ".join(bad))
            return 1
        # The system: the image, byte for byte.
        image_size = os.path.getsize(system_image)
        first, count = parts[HELIX_SYSTEM]
        if count * SECTOR < image_size:
            bad.append("the system's partition is smaller than the image")
        f.seek(first * SECTOR)
        h = hashlib.sha256()
        left = image_size
        while left:
            chunk = f.read(min(1 << 20, left))
            h.update(chunk)
            left -= len(chunk)
        same = h.hexdigest() == sha256_of(system_image)
        print(f"[i1] the system's partition is {system_image}, byte for byte: {'yes' if same else 'NO'}")
        if not same:
            bad.append("the system's partition is not the image")
        # The ESP and the data volume, out to files.
        os.makedirs(folder, exist_ok=True)
        for kind, name in ((ESP, "esp.img"), (HELIX_DATA, "data.img")):
            first, count = parts[kind]
            f.seek(first * SECTOR)
            with open(os.path.join(folder, name), "wb") as out:
                left = count * SECTOR
                while left:
                    chunk = f.read(min(1 << 20, left))
                    out.write(chunk)
                    left -= len(chunk)
    data_img = os.path.join(folder, "data.img")
    blocks = os.path.getsize(data_img) // 4096
    with open(data_img, "rb") as f:
        img = f.read(blocks * 4096)
    try:
        found = helixfs.check(img)
    except helixfs.Bad as why:
        bad.append(f"the data volume is not good: {why}")
        print("[i1] " + "; ".join(bad))
        return 1
    print(f"[i1] the data volume: version {found['version']}, generation {found['generation']}, "
          f"{found['in_use']} inodes in use, {found['free']} of {found['blocks']} blocks free")
    table = img[found["table_first"] * 4096:]

    def owner(path):
        n = found["where"][path][0]
        _, mode, u, g = struct.unpack_from("<HHII", table, (n - 1) * 128)
        return u, g, mode

    want = {"/": (0, 0, 0o755), f"/{user}": (uid, uid, 0o700), "/.helix": (0, 0, 0o755),
            "/.helix/passwd": (0, 0, 0o644), "/.helix/group": (0, 0, 0o644), "/.helix/shadow": (0, 0, 0o600)}
    for path, expected in want.items():
        if path not in found["where"]:
            bad.append(f"the data volume has no {path}")
            continue
        got = owner(path)
        print(f"[i1] {path}: {got[0]}:{got[1]} {got[2]:04o}")
        if got != expected:
            bad.append(f"{path} is {got}, not {expected}")
    passwd = found["files"].get("/.helix/passwd", b"").decode()
    shadow = found["files"].get("/.helix/shadow", b"").decode()
    if not passwd.startswith(f"{user}:x:{uid}:{uid}:") or not passwd.rstrip().endswith(f":/home/{user}:/bin/sh"):
        bad.append(f"/.helix/passwd is {passwd!r}")
    if not shadow.startswith(f"{user}:$helix-pbkdf2-sha256$100000$"):
        bad.append("/.helix/shadow has no entry of Hélix's form")
    if loader and os.path.exists(loader):
        print(f"[i1] the loader the ESP should have: {sha256_of(loader)}")
    if bad:
        print("[i1] BAD: " + "; ".join(bad))
        return 1
    print("[i1] the installed disk is good")
    return 0


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        return person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600)
    if len(sys.argv) == 8 and sys.argv[1] == "disk":
        return disk(sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], int(sys.argv[6]), sys.argv[7])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
