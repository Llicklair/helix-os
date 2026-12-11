#!/usr/bin/env python3
"""docs/nucleo.md, N14.1: the image a person boots, read by the host with no boot at all, with the
standard library and mtools only.

    n141.py <helix.img> [--first <file>]

What N14.1 asks of the image itself (that QEMU boots it alone is kernel/n14.sh with IMAGE=1):
- its four partitions, the boot one, Hélix's system twice (N19: slots A and B) and Hélix's data,
  and nothing else;
- **no test boot file**: the boot partition carries the loader (twice: where the firmware looks
  for it, and in \\HELIX\\PROGRAMS for «Instalar Hélix», N14.7) and `system.boot`, the file that
  makes a boot the system's own (startup.rs), and no other file;
- **no Linux kernel**: no file of the boot partition or of the sealed disk is a Linux boot image
  (the `HdrS` of its setup header, or a kernel's own banner), and none has a kernel's name
  (vmlinuz, bzImage, /boot, /lib/modules, a .ko);
- **no test's service**: no service of /etc/helix/services or services.d runs linux-check (mejora
  9's and S1's tests');
- **no account with a known password**: the sealed disk's accounts are the system's own, and none
  has a password at all (`!`); and the data volume has nobody: no account and no home;
- **the same bytes every time**: with --first, the image's SHA-256 is kept in that file the first
  time, and compared with it the next (made twice from the same commit, it must be the same).
"""
import hashlib
import os
import re
import struct
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import helixfs  # noqa: E402
from i1 import ESP, HELIX_DATA, HELIX_SYSTEM, SECTOR, guid, header  # noqa: E402

# What the boot partition of the image carries, and nothing else (kernel/run.sh, IMAGE=1).
# N19: each slot's kernel, and the kernel by itself for «Instalar Hélix» (/dev/helix/kernel).
BOOT_FILES = ["EFI/BOOT/BOOTX64.EFI", "HELIX/A/KERNEL", "HELIX/B/KERNEL", "HELIX/PROGRAMS/BOOTX64.EFI",
              "HELIX/PROGRAMS/KERNEL", "HELIX/PROGRAMS/system.boot"]
KERNEL_NAME = re.compile(r"(^|/)(vmlinu[xz][^/]*|bzImage[^/]*|initrd[^/]*|initramfs[^/]*)$|^/boot/|^/lib/modules/|^/usr/lib/modules/|\.ko(\.(xz|zst|gz))?$")
# A Linux kernel says this of itself, with its version after it ("Linux version 6.8.0-…"): the
# format string a program has ("Linux version %s") is not it.
BANNER = re.compile(rb"Linux version \d+\.\d+")


def linux_kernel(data):
    """Why `data` is a Linux kernel, or None: the setup header of a boot image (Documentation/
    arch/x86/boot.rst: 0xAA55 at 0x1FE and "HdrS" at 0x202), or a kernel's banner."""
    if len(data) > 0x206 and data[0x1FE:0x200] == b"\x55\xaa" and data[0x202:0x206] == b"HdrS":
        return "the setup header of a Linux boot image"
    if BANNER.search(data):
        return "a Linux kernel's banner"
    return None


def partitions(f, size):
    primary = header(read(f, 1, 1))
    backup = header(read(f, size // SECTOR - 1, 1))
    if primary is None or backup is None:
        return None
    entries = read(f, primary["entries"], primary["count"] * primary["size"] // SECTOR)
    parts = []
    for i in range(primary["count"]):
        e = entries[i * primary["size"]:(i + 1) * primary["size"]]
        if e[:16] != b"\0" * 16:
            first, last = struct.unpack_from("<QQ", e, 32)
            parts.append((guid(e[:16]), first, last - first + 1))
    return parts


def read(f, sector, count):
    f.seek(sector * SECTOR)
    return f.read(count * SECTOR)


def volume_of(partition):
    """The helixfs volume in `partition`: its blocks, without what the partition has after them."""
    for n in (0, 1):
        sb = helixfs.superblock_of(partition[n * helixfs.BLOCK:(n + 1) * helixfs.BLOCK])
        if sb is not None:
            return partition[:sb["blocks"] * helixfs.BLOCK]
    raise helixfs.Bad("no good superblock")


def boot_files(esp):
    """Every file of the FAT image `esp`, as {path: content}, with mtools."""
    env = dict(os.environ, MTOOLS_SKIP_CHECK="1")
    listed = subprocess.run(["mdir", "-/", "-b", "-i", esp, "::"], capture_output=True, text=True, env=env, check=True).stdout
    files = {}
    for line in listed.splitlines():
        path = line.strip()
        if not path.startswith("::/") or path.endswith("/"):
            continue
        got = subprocess.run(["mcopy", "-i", esp, path, "-"], capture_output=True, env=env)
        if got.returncode == 0:  # a folder is listed too, and is not a file to copy
            files[path[3:]] = got.stdout
    return files


def main(path, first_file):
    bad = []

    def check(what, good, detail=""):
        print(f"[n141] {'ok ' if good else 'BAD'} {what}{' ' + detail if detail else ''}", flush=True)
        if not good:
            bad.append(what)

    size = os.path.getsize(path)
    with open(path, "rb") as f:
        parts = partitions(f, size)
        check("the image has a good GPT, and its copy at the end", parts is not None)
        if parts is None:
            return 1
        kinds = sorted(p[0] for p in parts)
        want = sorted([ESP, HELIX_SYSTEM, HELIX_SYSTEM, HELIX_DATA])
        check("its partitions are the boot one, Hélix's system twice (slots A and B) and Hélix's data, and no other",
              kinds == want, f"({len(parts)} partitions)")
        if kinds != want:
            return 1
        # Slot A is the first of the system's type, the one the image's system is in.
        raw = {}
        for kind, first, count in parts:
            raw.setdefault(kind, read(f, first, count))

    # The boot partition: the loader and system.boot, and no test file.
    with tempfile.NamedTemporaryFile(suffix=".img") as esp:
        esp.write(raw[ESP])
        esp.flush()
        boot = boot_files(esp.name)
    check("the boot partition carries the loader, the slots' kernels and system.boot, and no test file",
          sorted(boot) == sorted(BOOT_FILES), f"({', '.join(sorted(boot))})")
    check("the loader «Instalar Hélix» copies is the one the firmware starts",
          "EFI/BOOT/BOOTX64.EFI" in boot and boot.get("EFI/BOOT/BOOTX64.EFI") == boot.get("HELIX/PROGRAMS/BOOTX64.EFI"))

    # The sealed disk: helixfs's own check, every file against its SHA-256.
    system = raw[HELIX_SYSTEM]
    try:
        sealed = helixfs.check(volume_of(system))
    except helixfs.Bad as why:
        check(f"the sealed disk is good ({why})", False)
        return 1
    check("the sealed disk is good", True, f"({len(sealed['files'])} files, table SHA-256 {sealed['table_sha256']})")

    # No Linux kernel, by what the files are and by what they are called.
    kernels = [f"boot partition {name}: {why}" for name, data in sorted(boot.items()) if (why := linux_kernel(data))]
    kernels += [f"{name}: {why}" for name, data in sorted(sealed["files"].items()) if (why := linux_kernel(data))]
    names = [name for name in list(sealed["files"]) + list(sealed["links"]) + sealed["folders"] if KERNEL_NAME.search(name)]
    check("no file of the image is a Linux kernel", not kernels, f"({'; '.join(kernels[:5])})" if kernels else
          f"({len(boot) + len(sealed['files'])} files read)")
    check("no file of the sealed disk has a kernel's name", not names, f"({', '.join(names[:5])})" if names else "")

    # No account with a known password: none with a password at all.
    passwd = [line.split(":") for line in sealed["files"].get("/etc/passwd", b"").decode().splitlines() if line]
    shadow = [line.split(":") for line in sealed["files"].get("/etc/shadow", b"").decode().splitlines() if line]
    check("the sealed disk has its accounts", bool(passwd) and bool(shadow),
          f"({', '.join(a[0] for a in passwd)})")
    with_password = [a[0] for a in shadow if len(a) < 2 or a[1] not in ("!", "*", "!!")]
    check("no account of the sealed disk has a password: nobody enters with one that is known", not with_password,
          f"({', '.join(with_password)})" if with_password else "")
    people = [a[0] for a in passwd if len(a) > 2 and a[2].isdigit() and int(a[2]) >= 1000]
    check("the sealed disk has no person's account, only the system's own", not people,
          f"({', '.join(people)})" if people else "")

    # No test's service: every service of /etc/helix/services and services.d is the system's own,
    # and none runs linux-check, the tests' program (mejora 9's, S1's).
    services = []
    for name, data in sealed["files"].items():
        if name == "/etc/helix/services" or name.startswith("/etc/helix/services.d/"):
            for line in data.decode("utf-8", "replace").splitlines():
                words = line.split()
                if words and not words[0].startswith("#"):
                    services.append((name, words))
    tests = [f"{w[0]} ({p})" for p, w in services if any(x.endswith("/linux-check") for x in w)]
    check("no service of the sealed disk is a test's: none runs linux-check", not tests,
          f"({', '.join(tests)})" if tests else f"({', '.join(w[0] for _, w in services)})")

    # The data volume: good, and with nobody.
    data = raw[HELIX_DATA]
    try:
        volume = helixfs.check(volume_of(data))
    except helixfs.Bad as why:
        check(f"the data volume is good ({why})", False)
        return 1
    there = sorted(p for p in list(volume["files"]) + volume["folders"] + list(volume["links"]) if p != "/")
    check("the data volume is good, and has nobody: no account, no home and nothing learned", not there,
          f"({', '.join(there[:8])})" if there else f"({volume['free']} of {volume['blocks']} blocks free)")

    # The same bytes every time.
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    sha = h.hexdigest()
    print(f"[n141] the image: {size} bytes, SHA-256 {sha}")
    if first_file:
        if os.path.exists(first_file):
            before = open(first_file, encoding="ascii").read().strip()
            check("made again, the image is the same byte for byte", before == sha, f"(the first time, {before})")
        else:
            with open(first_file, "w", encoding="ascii") as f:
                f.write(sha + "\n")
            print(f"[n141] kept in {first_file}: make the image again and run this again, and the two are compared")

    print(f"[n141] {'BAD: ' + '; '.join(bad) if bad else 'the image is what N14.1 asks, as far as the host reads it'}")
    return 1 if bad else 0


if __name__ == "__main__":
    args = sys.argv[1:]
    first = None
    if "--first" in args:
        at = args.index("--first")
        first = args[at + 1] if at + 1 < len(args) else None
        args = args[:at] + args[at + 2:]
    if len(args) != 1 or (first is None and "--first" in sys.argv):
        print(__doc__)
        sys.exit(2)
    sys.exit(main(args[0], first))
