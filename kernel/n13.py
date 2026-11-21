#!/usr/bin/env python3
"""Hito N13 (docs/nucleo.md): the host's side of kernel/n13.sh, with the standard library only.

  n13.py inject <qmp socket> <serial log> <screenshots prefix> [seconds]
      Each time the boot says "N13 shot N", takes the screenshot (PREFIX-N.ppm) through QEMU's
      QMP and says so with F11; after the second, it sends E2's input instead (a click in the
      quick note, h, o, l, a, and a double click on the icon of Archivos) and then F12.
  n13.py cpio <root folder> <init> <module> <out.cpio>
      The initramfs of kernel/n13.sh's Linux: the folder as it is (folders, files with their
      modes, links), /bin/sh a link to BusyBox, /tmp for anyone, the init, and the module
      virtio_input as Ubuntu keeps it.
  n13.py compare <hélix serial> <linux serial> <hélix prefix> <linux prefix> <rtc base>
      E1, E2 and E5 with the screenshots; every line starting with "N13 " the same on both;
      E6 with each one's clocks against the time QEMU's clock started at (seconds since 1970);
      and what was measured (E8). Says what it finds, and exits with 0 only if E1, E2, E5 and E6
      are met.
"""
import os
import stat
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, keys, ppm, wait_for  # noqa: E402

TAKEN = ["f11"]
END = ["f12"]
NOTE_KEYS = [["h"], ["o"], ["l"], ["a"]]
# Seconds between the parts of E2's input (the click, the keys, the pointer to Archivos, the double
# click, F12).
PAUSE = 4


def screen_size(serial, seconds):
    ready = wait_for(serial, "N13 helix-display: ready on", seconds)
    if not ready or "the screen " not in ready:
        return None
    return tuple(map(int, ready.split("the screen ")[1].split(",")[0].strip().split("x")))


def pointer(q, size, x, y):
    # The server takes value * width / 32768 (virtio's range): the least value that gives x.
    w, h = size
    q.events("tab0", [{"type": "abs", "data": {"axis": "x", "value": -(-x * 32768 // w)}},
                      {"type": "abs", "data": {"axis": "y", "value": -(-y * 32768 // h)}}])
    time.sleep(0.5)


def click(q, times=1):
    for _ in range(times):
        for down in (True, False):
            q.events("tab0", [{"type": "btn", "data": {"down": down, "button": "left"}}])
            time.sleep(0.1)


def places(size):
    """Where E2's input goes: the quick note (the last widget of the right column) and the icon
    of Archivos (the first of the desktop), as ui/shell.css lays them out at this size."""
    w, _ = size
    return {"note": (w - 160, 420), "files": (56, 85)}


def inject(qmp, serial, prefix, seconds=7200):
    q = Qmp(qmp)
    end = time.time() + seconds
    size = None
    for n in (1, 2, 3):
        # "N13 shot N", unless the boot ends first (its verdict: PASS or FAIL).
        said = None
        while time.time() < end and not said:
            said = wait_for(serial, f"N13 shot {n}", 5) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1)
        if not said or not said.startswith("N13 shot"):
            print(f"[n13] the boot never said \"N13 shot {n}\" ({said or 'it did not end either'})")
            return 1
        # The first step said where the screen is before its shot.
        size = size or screen_size(serial, 1)
        if not size:
            print("[n13] the boot never said where its screen is")
            return 1
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        time.sleep(1)
        if n == 2:
            at = places(size)
            # A pause after each part (2026-11-14): without them, on Hélix and on Linux alike, the
            # note kept "ol" and the double click opened nothing. WebKit sends the pointer's events
            # and the keyboard's to the page in two queues, each waiting for the page to take the
            # one before; under emulation, most likely, a key overtook the click that focuses the
            # note, and the double click the last key. The same input, in the same order, given
            # time to arrive in that order.
            pointer(q, size, *at["note"])
            click(q)
            time.sleep(PAUSE)
            for k in NOTE_KEYS:
                keys(q, k)
            time.sleep(PAUSE)
            pointer(q, size, *at["files"])
            time.sleep(PAUSE)
            click(q, 2)
            time.sleep(PAUSE)
            keys(q, END)
            print(f"[n13] shot 2 taken; E2's input sent: a click at {at['note']}, keys {NOTE_KEYS}, a double click at {at['files']}, F12")
        else:
            keys(q, TAKEN)
            print(f"[n13] shot {n} taken ({prefix}-{n}.ppm), F11")
    return 0


def cpio(root, init, module, out):
    data = bytearray()
    ino = 0

    def entry(name, mode, body=b"", rdev=(0, 0)):
        nonlocal ino, data
        ino += 1
        # The name's size in bytes, not in letters: J1's ca-certificates has names with tildes
        # (Linux said "Initramfs unpacking failed: malformed archive").
        raw = name.encode()
        fields = [ino, mode, 0, 0, 2 if stat.S_ISDIR(mode) else 1, 0, len(body), 0, 0, rdev[0], rdev[1], len(raw) + 1, 0]
        data += ("070701" + "".join(f"{x:08x}" for x in fields)).encode() + raw + b"\0"
        data += b"\0" * (-len(data) % 4)
        data += body + b"\0" * (-len(body) % 4)

    for d in ("dev", "proc", "sys", "bin"):
        entry(d, 0o040755)
    entry("tmp", 0o041777)
    entry("dev/console", 0o020600, rdev=(5, 1))
    for top, folders, names in os.walk(root):
        folders.sort()
        for n in sorted(folders + names):
            full = os.path.join(top, n)
            rel = os.path.relpath(full, root).replace(os.sep, "/")
            if rel in ("dev", "proc", "sys", "bin", "tmp"):
                continue
            st = os.lstat(full)
            if stat.S_ISLNK(st.st_mode):
                entry(rel, 0o120777, os.readlink(full).encode())
            elif stat.S_ISDIR(st.st_mode):
                entry(rel, 0o040755)
            else:
                entry(rel, 0o100755 if st.st_mode & 0o111 else 0o100644, open(full, "rb").read())
    entry("bin/sh", 0o120777, b"/usr/bin/busybox")
    entry("init", 0o100755, open(init, "rb").read())
    entry(os.path.basename(module), 0o100644, open(module, "rb").read())
    entry("TRAILER!!!", 0)
    open(out, "wb").write(data)
    print(f"[n13] {out}: {ino} entries, {len(data) >> 20} MiB")
    return 0


def lines(path, start="N13 "):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith(start):
            out.append(line)
    return out


def same_shot(a, b):
    return os.path.exists(a) and os.path.exists(b) and ppm(a) == ppm(b)


def clocks(log):
    """realtime - monotonic of each "N13-MEASURED ...: realtime R monotonic M free F KiB"."""
    out = []
    for line in lines(log, "N13-MEASURED "):
        words = line.split()
        if "realtime" in words:
            r = float(words[words.index("realtime") + 1])
            m = float(words[words.index("monotonic") + 1])
            out.append((line.split(":")[0], r, m, int(words[words.index("free") + 1]), r - m))
    return out


def compare(helix_log, linux_log, helix_prefix, linux_prefix, base):
    base = float(base)
    fine = True
    e1 = same_shot(f"{helix_prefix}-1.ppm", f"{linux_prefix}-1.ppm")
    print(f"[n13] E1: the desktop's screenshots of Hélix and Linux are the same, byte for byte: {'yes' if e1 else 'NO'}")
    a, b = lines(helix_log), lines(linux_log)
    windows = [l for l in a if "settled; windows:" in l]
    e2_shot = same_shot(f"{helix_prefix}-3.ppm", f"{linux_prefix}-3.ppm")
    e2_files = bool(windows) and "Archivos" in windows[-1]
    note_a = [l for l in a if l.startswith("N13 note: ")]
    note_b = [l for l in b if l.startswith("N13 note: ")]
    e2_note = note_a == note_b == ["N13 note: hola"]
    e2 = e2_shot and e2_files and e2_note
    print(f"[n13] E2: after the input, the screenshots the same ({'yes' if e2_shot else 'NO'}); Archivos open ({windows[-1] if windows else 'no windows said'!r}); the note keeps \"hola\" on both ({note_a} {note_b})")
    e5 = same_shot(f"{helix_prefix}-2.ppm", f"{helix_prefix}-1.ppm") and same_shot(f"{linux_prefix}-2.ppm", f"{linux_prefix}-1.ppm")
    print(f"[n13] E5: after the web process was killed, each system's screenshot is its E1's again: {'yes' if e5 else 'NO'}")
    same_lines = a == b and len(a) > 0
    print(f"[n13] the {len(a)} lines \"N13 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print(f"[n13]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
    e6 = True
    for name, log in (("Hélix", helix_log), ("Linux", linux_log)):
        c = clocks(log)
        good = bool(c) and all(0 <= boot - base <= 5 for _, _, _, _, boot in c)
        e6 &= good
        said = ", ".join(f"{what}: wall clock less time since boot {boot - base:+.3f} s" for what, _, _, _, boot in c)
        print(f"[n13] E6, {name}: {said or 'no clocks said'} ({'ok' if good else 'NO'})")
    for name, log in (("Hélix", helix_log), ("Linux", linux_log)):
        c = clocks(log)
        if len(c) >= 2:
            load = c[1][2] - c[0][2]
            used = c[0][3] - c[1][3]
            print(f"[n13] E8, {name}: the desktop loaded {load:.1f} s after the kiosk started; the session took {used} KiB of free memory")
    fine = e1 and e2 and e5 and e6 and same_lines
    return 0 if fine else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 7200)
    if len(sys.argv) == 6 and sys.argv[1] == "cpio":
        return cpio(*sys.argv[2:])
    if len(sys.argv) == 7 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
