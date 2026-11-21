#!/usr/bin/env python3
"""ampliacion.md, D5: the host's side of kernel/d5.sh, with the standard library only.

  d5.py inject <qmp socket> <serial log> [seconds]
      Waits for "D5 ready" on the serial log, then sends through QEMU's QMP the same input to
      every system: on the keyboard h, o, l, a, Shift with a, and Enter; the mouse moved twice;
      the tablet to three places; the left and the right buttons; the wheel up and down. Then it
      plugs a second keyboard in (device_add), waits for "D5 device d", types u, s and b on it,
      takes it out (device_del), waits for "D5 gone d", and last sends F12 on the first, which
      tells the program the input is over. Keys are held 50 ms: Linux repeats a key held 250.
  d5.py cpio <root folder> <init> <out.cpio> <module>...
      The initramfs of kernel/d5.sh's Linux: the folder's files where they are, /bin/sh a link
      to BusyBox, the init, and the kernel modules, compressed as Ubuntu keeps them, at its root.
  d5.py compare <hélix serial> <linux serial>
      Every line starting with "D5 " the same on both, in the same order. Exits with 0 only if
      they are.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, wait_for  # noqa: E402

KEYS = [["h"], ["o"], ["l"], ["a"], ["shift", "a"], ["ret"]]
MOVES = [(10, 5), (-20, 0)]
PLACES = [(8192, 8192), (16384, 12288), (24576, 24576)]
SECOND_KEYS = [["u"], ["s"], ["b"]]


def send(q, *events):
    q.call("input-send-event", events=list(events))


def keys(q, names):
    for down in (True, False):
        for name in names if down else list(reversed(names)):
            send(q, {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}})
            time.sleep(0.05)
    time.sleep(0.3)


def button(q, name):
    for down in (True, False):
        send(q, {"type": "btn", "data": {"down": down, "button": name}})
        time.sleep(0.3)


def inject(qmp, serial, seconds=1800):
    if not wait_for(serial, "D5 ready", seconds):
        print("[d5] the program never said it was ready")
        return 1
    q = Qmp(qmp)
    for k in KEYS:
        keys(q, k)
    for dx, dy in MOVES:
        send(q, {"type": "rel", "data": {"axis": "x", "value": dx}}, {"type": "rel", "data": {"axis": "y", "value": dy}})
        time.sleep(0.5)
    for x, y in PLACES:
        send(q, {"type": "abs", "data": {"axis": "x", "value": x}}, {"type": "abs", "data": {"axis": "y", "value": y}})
        time.sleep(0.5)
    for name in ("left", "right", "wheel-up", "wheel-down"):
        button(q, name)
    q.call("device_add", driver="usb-kbd", id="kbd1", bus="xhci.0")
    plugged = wait_for(serial, "D5 device d", 120)
    if plugged:
        for k in SECOND_KEYS:
            keys(q, k)
    q.call("device_del", id="kbd1")
    unplugged = wait_for(serial, "D5 gone d", 120)
    keys(q, ["f12"])
    print(f"[d5] input sent: keys {KEYS}, moves {MOVES}, places {PLACES}, buttons and wheel; a second keyboard "
          f"{'seen' if plugged else 'NOT seen'}, keys {SECOND_KEYS}, {'gone' if unplugged else 'NOT seen to go'}; F12")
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
    for d in ("dev", "proc", "sys", "tmp", "bin"):
        made.add(d)
        entry(d, 0o040755)
    entry("dev/console", 0o020600, rdev=(5, 1))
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
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("latin-1")
        if line.startswith("D5 "):
            out.append(line)
    return out


def compare(helix_log, linux_log):
    a, b = lines(helix_log), lines(linux_log)
    same = a == b and len(a) > 0
    print(f"[d5] the {len(a)} lines \"D5 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same else 'NO'}")
    if not same:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print(f"[d5]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
        for line in a[max(0, i - 3):i + 6]:
            print(f"[d5]   Hélix: {line}")
        for line in b[max(0, i - 3):i + 6]:
            print(f"[d5]   Linux: {line}")
    return 0 if same else 1


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800)
    if len(sys.argv) >= 5 and sys.argv[1] == "cpio":
        return cpio(*sys.argv[2:])
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
