#!/usr/bin/env python3
"""ampliacion.md, D8: the host's side of kernel/d8.sh and kernel/d8-images.sh, with the standard
library only.

  d8.py tree <folder> fat32|exfat
      The files of a test stick, with fixed bytes and dates: long names, accents and other
      scripts, folders inside folders, an empty file, a file of 5 MiB, and on the FAT32 one a
      file of 64 MiB too (D8.5). Their dates are 2026-11-20 10:00 UTC.
  d8.py exfat-fill <image> <folder>
      The files and folders of the folder into the empty exFAT volume mkfs.exfat made, by the
      exFAT specification (no FUSE, no mount): every file in one run of clusters but partido.bin,
      in two around tapón.bin, whose clusters go by the FAT.
  d8.py listing <mounted folder> [--sha]
      One JSON line per thing under the folder (the folder itself as ""), sorted by path: what
      lstat says of it (mode, links, owner, group, size, blocks, mtime) and, with --sha, the
      SHA-256 of each file. What a Linux of the development machine says of the stick, for
      kernel/helix-user/src/bin/fat/tests.rs.
  d8.py inject <qmp socket> <serial log> [seconds] [helix|linux]
      The person of kernel/d8.sh, through QEMU's QMP: when the boot says "D8-swap", the FAT32
      stick goes (device_del) and the exFAT one comes (device_add); on Hélix, when it says
      "D8-pull", the exFAT one goes while a program reads it, and when it says "D8-again", it
      comes back.
  d8.py expected-write
      What the FAT32 stick has after D8.2's steps, as kernel/d8-check.sh reads its list.
  d8.py cpio <root folder> <init> <out.cpio> <module>...
      The initramfs of kernel/d8.sh's Linux (as d5.py's), with /etc/passwd and /etc/group for
      helix and ana, and the folders /media and /home.
  d8.py compare <hélix serial> <linux serial>
      Every line starting with "D8 " the same on both, in the same order, but what the
      design's note leaves out ("D8 root ...": .. and total of the stick's root, and its . on
      exFAT) and what only one system can say ("D8 helix ...", "D8 linux ...": its times). Exits
      with 0 only if they are.
"""
import calendar
import hashlib
import json
import os
import re
import stat
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

WHEN = calendar.timegm((2026, 11, 20, 10, 0, 0))
MIB = 1 << 20


def pattern(seed, n):
    """`n` bytes that depend only on `seed`: SHA-512 in counter mode."""
    out = bytearray()
    i = 0
    while len(out) < n:
        out += hashlib.sha512(seed + i.to_bytes(8, "little")).digest()
        i += 1
    return bytes(out[:n])


def files_of(kind):
    """{relative path: bytes} of the stick of `kind`."""
    texts = {
        "Canción de cuna.txt": "Duérmete, niño, duérmete ya,\nque viene el coco y te comerá.\n",
        "Ñandú y pingüino — 日本語.txt": "Un ñandú, un pingüino y un poco de japonés: 日本語.\n",
        "Un nombre de fichero muy largo, de más de cien caracteres, para que ocupe varias entradas de nombre largo seguidas.txt":
            "Largo de verdad.\n",
        "vacío.txt": "",
        "Carpeta/otra.txt": "Otra más.\n",
        "Carpeta/Más adentro/hoja.txt": "Una hoja, dos carpetas más abajo.\n",
        "Fotos del verano/Atardecer en la playa.txt": "No es una foto, pero casi.\n",
    }
    out = {path: text.encode() for path, text in texts.items()}
    out["Fotos del verano/playa.jpg"] = pattern(b"playa", 3000)
    out["grande.bin"] = pattern(b"grande", 5 * MIB)
    if kind == "fat32":
        out["LEEME.TXT"] = "Memoria de prueba de Hélix (FAT32).\n".encode()
        out["notas.txt"] = b"una nota\n"
        out["solo-lectura.txt"] = "Este fichero tiene el atributo de solo lectura.\n".encode()
        out["datos64.bin"] = pattern(b"datos64", 64 * MIB)
    else:
        out["Léeme.txt"] = "Memoria de prueba de Hélix (exFAT).\n".encode()
        # A file in two pieces, around another (d8.py exfat-fill): its clusters go by the FAT.
        out["tapón.bin"] = pattern(b"tapon", MIB)
        out["partido.bin"] = pattern(b"partido", 3 * MIB)
    return out


def tree(folder, kind):
    for path, data in sorted(files_of(kind).items()):
        full = os.path.join(folder, *path.split("/"))
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "wb") as f:
            f.write(data)
    for top, dirs, names in os.walk(folder, topdown=False):
        for n in dirs + names:
            os.utime(os.path.join(top, n), (WHEN, WHEN))
    os.utime(folder, (WHEN, WHEN))
    return 0


def exfat_fill(image, folder):
    """The files and folders of `folder` into the empty exFAT volume of `image` (as mkfs.exfat
    leaves it), by the exFAT specification: each file in one run of clusters (NoFatChain), but
    partido.bin, in two (its clusters by the FAT), around tapón.bin; the allocation bitmap, entry
    sets with their checksum and name hash (by the volume's up-case table), and dates of WHEN in
    UTC. No FUSE and no mount: what exfatprogs' fsck.exfat checks, and Linux's exfat reads."""
    img = bytearray(open(image, "rb").read())
    u16 = lambda at: int.from_bytes(img[at:at + 2], "little")
    u32 = lambda at: int.from_bytes(img[at:at + 4], "little")
    bps = 1 << img[108]
    cluster = bps << img[109]
    fat_at = u32(80) * bps
    heap = u32(88) * bps
    count = u32(92)
    root = u32(96)
    off = lambda c: heap + (c - 2) * cluster
    bitmap = upcase = None
    for i in range(0, cluster, 32):
        t = img[off(root) + i]
        if t == 0x81:
            bitmap = (u32(off(root) + i + 20), int.from_bytes(img[off(root) + i + 24:off(root) + i + 32], "little"))
        if t == 0x82:
            upcase = (u32(off(root) + i + 20), int.from_bytes(img[off(root) + i + 24:off(root) + i + 32], "little"))
    raw = img[off(upcase[0]):off(upcase[0]) + upcase[1]]
    units = [int.from_bytes(raw[i:i + 2], "little") for i in range(0, len(raw) - 1, 2)]
    table = []
    i = 0
    while i < len(units):
        if units[i] == 0xFFFF and i + 1 < len(units):
            table += range(len(table), len(table) + units[i + 1])
            i += 2
        else:
            table.append(units[i])
            i += 1
    up = lambda u: table[u] if u < len(table) else u
    bits = bitmap[0]

    def used(c):
        return img[off(bits) + (c - 2) // 8] >> ((c - 2) % 8) & 1

    def take(c):
        img[off(bits) + (c - 2) // 8] |= 1 << ((c - 2) % 8)

    cursor = [2]

    def run(n):
        """n free clusters in a row, from the cursor on."""
        c = cursor[0]
        while any(used(c + k) for k in range(n)):
            c += 1
        for k in range(n):
            take(c + k)
        cursor[0] = c + n
        return c

    def chain(clusters):
        for a, b in zip(clusters, clusters[1:] + [0xFFFFFFFF]):
            img[fat_at + a * 4:fat_at + a * 4 + 4] = b.to_bytes(4, "little")

    (d, t) = dos(WHEN)
    stamp = (d << 16 | t).to_bytes(4, "little")

    def entry_set(name, folder, first, size, contiguous):
        name16 = name.encode("utf-16-le")
        n = len(name16) // 2
        names = (n + 14) // 15
        e = bytearray(32 * (2 + names))
        e[0] = 0x85
        e[1] = 1 + names
        e[4:6] = (0x10 if folder else 0x20).to_bytes(2, "little")
        for at in (8, 12, 16):
            e[at:at + 4] = stamp
        e[22] = e[23] = e[24] = 0x80
        s = e[32:64]
        s[0] = 0xC0
        s[1] = 0x01 | (0x02 if contiguous else 0)
        s[3] = n
        h = 0
        for k in range(n):
            u = up(int.from_bytes(name16[2 * k:2 * k + 2], "little"))
            for byte in (u & 0xFF, u >> 8):
                h = (((h << 15) | (h >> 1)) & 0xFFFF) + byte & 0xFFFF
        s[4:6] = h.to_bytes(2, "little")
        s[8:16] = size.to_bytes(8, "little")
        s[20:24] = first.to_bytes(4, "little")
        s[24:32] = size.to_bytes(8, "little")
        e[32:64] = s
        for k in range(names):
            at = 64 + k * 32
            e[at] = 0xC1
            part = name16[k * 30:(k + 1) * 30]
            e[at + 2:at + 2 + len(part)] = part
        c = 0
        for k, byte in enumerate(e):
            if k in (2, 3):
                continue
            c = (((c << 15) | (c >> 1)) & 0xFFFF) + byte & 0xFFFF
        e[2:4] = c.to_bytes(2, "little")
        return bytes(e)

    def place(dir_cluster, entries):
        """Entries at the end of a folder of one cluster."""
        base = off(dir_cluster)
        at = 0
        while img[base + at] != 0:
            at += 32
        assert at + len(entries) <= cluster, "a folder of one cluster is full"
        img[base + at:base + at + len(entries)] = entries

    def fill(path, dir_cluster):
        names = sorted(os.listdir(path))
        # tapón.bin before partido.bin: the hole it leaves is partido.bin's first run.
        if "partido.bin" in names and "tapón.bin" in names:
            names.remove("partido.bin")
            names.append("partido.bin")
        for name in names:
            full = os.path.join(path, name)
            if os.path.isdir(full):
                c = run(1)
                img[off(c):off(c) + cluster] = bytes(cluster)
                place(dir_cluster, entry_set(name, True, c, cluster, True))
                fill(full, c)
                continue
            data = open(full, "rb").read()
            n = (len(data) + cluster - 1) // cluster
            if n == 0:
                place(dir_cluster, entry_set(name, False, 0, 0, False))
                continue
            if name == "tapón.bin":
                cursor[0] += 256  # a hole for partido.bin
                first = run(n)
                clusters = list(range(first, first + n))
                hole = first - 256
            elif name == "partido.bin":
                head = list(range(hole, hole + 256))
                for c in head:
                    take(c)
                tail = run(n - 256)
                clusters = head + list(range(tail, tail + n - 256))
            else:
                first = run(n)
                clusters = list(range(first, first + n))
            contiguous = clusters == list(range(clusters[0], clusters[0] + n))
            if not contiguous:
                chain(clusters)
            for k, c in enumerate(clusters):
                piece = data[k * cluster:(k + 1) * cluster]
                img[off(c):off(c) + len(piece)] = piece
            place(dir_cluster, entry_set(name, False, clusters[0], len(data), contiguous))

    hole = 0
    fill(folder, root)
    in_use = sum(used(c) for c in range(2, count + 2))
    img[112] = in_use * 100 // count
    open(image, "wb").write(img)
    return 0


def dos(t):
    """Seconds since 1970 (UTC) as a DOS date and time."""
    g = time.gmtime(t)
    return ((g.tm_year - 1980) << 9 | g.tm_mon << 5 | g.tm_mday, g.tm_hour << 11 | g.tm_min << 5 | g.tm_sec // 2)


def listing(folder, sha=False):
    rows = [("", os.lstat(folder))]
    for top, dirs, names in os.walk(folder):
        for n in dirs + names:
            full = os.path.join(top, n)
            rows.append((os.path.relpath(full, folder).replace(os.sep, "/"), os.lstat(full)))
    for path, st in sorted(rows):
        row = {"path": path, "mode": st.st_mode, "nlink": st.st_nlink, "uid": st.st_uid, "gid": st.st_gid,
               "size": st.st_size, "blocks": st.st_blocks, "mtime": int(st.st_mtime), "mtime_ns": st.st_mtime_ns % 10**9}
        if sha and stat.S_ISREG(st.st_mode):
            with open(os.path.join(folder, *path.split("/")), "rb") as f:
                row["sha256"] = hashlib.sha256(f.read()).hexdigest()
        print(json.dumps(row, ensure_ascii=False))
    return 0


def inject(qmp, serial, seconds=1800, system="helix"):
    """The person: the sticks swapped at "D8-swap"; on Hélix, the exFAT one pulled out at "D8-pull"
    and plugged in again at "D8-again"."""
    from n12 import Qmp, wait_for
    if not wait_for(serial, "D8-swap", seconds):
        print("[d8] the boot never asked for the exFAT stick")
        return 1
    q = Qmp(qmp)
    q.call("device_del", id="stick0")
    time.sleep(3)
    q.call("device_add", driver="usb-storage", id="stick1", bus="xhci.0", drive="exfat", removable=True)
    print("[d8] the FAT32 stick out, the exFAT one in")
    if system != "helix":
        return 0
    if not wait_for(serial, "D8-pull", seconds):
        print("[d8] the boot never asked to pull the stick out")
        return 1
    q.call("device_del", id="stick1")
    print("[d8] the exFAT stick pulled out while a program reads it")
    if not wait_for(serial, "D8-again", seconds):
        print("[d8] the boot never asked for the stick again")
        return 1
    time.sleep(2)
    q.call("device_add", driver="usb-storage", id="stick2", bus="xhci.0", drive="exfat", removable=True)
    print("[d8] the exFAT stick in again")
    return 0


def expected_write():
    """What the FAT32 stick has after D8.2's steps (kernel/d8-steps.sh write), as kernel/d8-check.sh
    reads its list: "path<TAB>sha256" for each file, "path/" for each folder."""
    files = files_of("fat32")
    # mtools wrote vacío.txt with a short name only, in code page 850; Linux reads it in 437.
    files["vac\u2553o.txt"] = files.pop("vacío.txt")
    files["Carpeta nueva/copia de grande.bin"] = files["grande.bin"]
    files["Notas renombradas.txt"] = files.pop("notas.txt")
    files["Carpeta nueva/otra (movida).txt"] = files.pop("Carpeta/otra.txt")
    del files["LEEME.TXT"]
    for k in [k for k in files if k.startswith("Fotos del verano/")]:
        del files[k]
    lines = set()
    for path, data in files.items():
        lines.add(f"{path}\t{hashlib.sha256(data).hexdigest()}")
        parts = path.split("/")[:-1]
        for i in range(1, len(parts) + 1):
            lines.add("/".join(parts[:i]) + "/")
    sys.stdout.buffer.write("".join(l + "\n" for l in sorted(lines)).encode())
    return 0


def cpio(root, init, out, *modules):
    data = bytearray()
    ino = 0

    def entry(name, mode, body=b"", rdev=(0, 0)):
        nonlocal ino, data
        ino += 1
        fields = [ino, mode, 0, 0, 2 if mode & 0o040000 else 1, 0, len(body), 0, 0, rdev[0], rdev[1], len(name.encode()) + 1, 0]
        data += ("070701" + "".join(f"{x:08x}" for x in fields)).encode() + name.encode() + b"\0"
        data += b"\0" * (-len(data) % 4)
        data += body + b"\0" * (-len(body) % 4)

    made = set()
    for d in ("dev", "proc", "sys", "tmp", "bin", "etc", "media", "home"):
        made.add(d)
        entry(d, 0o040755)
    entry("dev/console", 0o020600, rdev=(5, 1))
    entry("etc/passwd", 0o100644, b"helix:x:1000:1000:Helix:/wine:/bin/sh\nana:x:1001:1001:Ana:/home/ana:/bin/sh\n")
    entry("etc/group", 0o100644, b"helix:x:1000:\nana:x:1001:\n")
    for top, _, names in sorted(os.walk(root)):
        for n in sorted(names):
            full = os.path.join(top, n)
            rel = os.path.relpath(full, root).replace(os.sep, "/")
            parts = rel.split("/")[:-1]
            for i in range(1, len(parts) + 1):
                d = "/".join(parts[:i])
                if d not in made:
                    made.add(d)
                    entry(d, 0o040755)
            entry(rel, 0o100755, open(full, "rb").read())
    entry("bin/sh", 0o120777, b"/usr/bin/busybox")
    entry("init", 0o100755, open(init, "rb").read())
    for m in modules:
        entry(os.path.basename(m), 0o100644, open(m, "rb").read())
    entry("TRAILER!!!", 0)
    open(out, "wb").write(data)
    return 0


def lines(path):
    """The lines "D8 ..." of a serial log, without what OVMF writes to the terminal before them."""
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", raw.strip(b"\r").decode("utf-8", "replace"))
        if line.startswith("D8 ") and not line.startswith(("D8 root ", "D8 helix ", "D8 linux ")):
            out.append(line)
    return out


def compare(helix_log, linux_log):
    a, b = lines(helix_log), lines(linux_log)
    same = a == b and len(a) > 0
    print(f"[d8] the {len(a)} lines \"D8 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same else 'NO'}")
    if not same:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print(f"[d8]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
        for line in a[max(0, i - 3):i + 6]:
            print(f"[d8]   Hélix: {line}")
        for line in b[max(0, i - 3):i + 6]:
            print(f"[d8]   Linux: {line}")
    return 0 if same else 1


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "tree":
        return tree(sys.argv[2], sys.argv[3])
    if len(sys.argv) == 4 and sys.argv[1] == "exfat-fill":
        return exfat_fill(sys.argv[2], sys.argv[3])
    if len(sys.argv) >= 3 and sys.argv[1] == "listing":
        return listing(sys.argv[2], "--sha" in sys.argv[3:])
    if len(sys.argv) >= 4 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800,
                      sys.argv[5] if len(sys.argv) > 5 else "helix")
    if len(sys.argv) == 2 and sys.argv[1] == "expected-write":
        return expected_write()
    if len(sys.argv) >= 5 and sys.argv[1] == "cpio":
        return cpio(*sys.argv[2:])
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
