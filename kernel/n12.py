#!/usr/bin/env python3
"""Hito N12 (docs/nucleo.md): the host's side of kernel/n12.sh, with the standard library only.

  n12.py inject <qmp socket> <serial log> <screenshot.ppm> [seconds]
      Waits for "N12 ready" on the serial log, then sends through QEMU's QMP the same input to
      every system: the tablet (tab0) to three places in wev's window and a left click, and on
      the keyboard (kbd0) h, o, l, a, Shift with a, and Enter. It takes the screenshot, and
      last it sends F12, which tells the test the input is over.
  n12.py cpio <root folder> <init> <module> <out.cpio>
      The initramfs of kernel/n12.sh's Linux: the folder's files where they are, /bin/sh a link
      to BusyBox, the init, and the kernel module virtio_input as Ubuntu keeps it, compressed.
  n12.py compare <hélix serial> <linux serial> <hélix.ppm> <linux.ppm>
      Q1 and Q2: the two screenshots, byte for byte, and wev's pattern where its window is;
      every line starting with "N12 " the same on both, in the same order. Says what it finds,
      and exits with 0 only if everything is.
"""
import json
import os
import socket
import struct
import sys
import time

# Where wev's window is (the server's first place) and its size, and where the pointer goes.
WINDOW = (32, 32, 640, 480)
PLACES = [(100, 100), (300, 200), (500, 400)]
KEYS = [["h"], ["o"], ["l"], ["a"], ["shift", "a"], ["ret"]]
END_KEY = ["f12"]


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        for _ in range(600):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.1)
        self.f = self.s.makefile("rw")
        self.f.readline()  # the greeting
        self.call("qmp_capabilities")

    def call(self, command, **arguments):
        self.f.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.f.flush()
        while True:
            reply = json.loads(self.f.readline())
            if "return" in reply or "error" in reply:
                if "error" in reply:
                    print(f"[n12] QMP {command}: {reply['error']}")
                return reply

    def events(self, device, events):
        # Without QMP's `device`, which makes QEMU 8.2 abort with -display none ("Property
        # 'qemu-fixed-text-console.device' not found"): QEMU gives each event to the active
        # device of its kind, which a virtio-input device is once its driver has it ready, and
        # only the tablet takes absolute positions. `device` stays to say which is meant.
        self.call("input-send-event", events=events)


def wait_for(path, text, seconds):
    end = time.time() + seconds
    while time.time() < end:
        try:
            with open(path, "rb") as f:
                data = f.read()
            for line in data.split(b"\n"):
                if line.strip(b"\r").startswith(text.encode()):
                    return line.decode("latin-1")
        except OSError:
            pass
        time.sleep(0.2)
    return None


def keys(q, names):
    for down in (True, False):
        order = names if down else list(reversed(names))
        for name in order:
            q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])
            time.sleep(0.3)


def inject(qmp, serial, ppm, seconds=1800):
    ready = wait_for(serial, "N12 helix-display: ready on", seconds)
    if not wait_for(serial, "N12 ready", seconds) or not ready or "the screen " not in ready:
        print(f"[n12] the test never said it was ready (or not its screen: {ready!r})")
        return 1
    width, height = map(int, ready.split("the screen ")[1].split(",")[0].strip().split("x"))
    q = Qmp(qmp)
    for (x, y) in PLACES:
        # The server takes value * width / 32768 (virtio's range): the least value that gives x.
        vx, vy = -(-x * 32768 // width), -(-y * 32768 // height)
        q.events("tab0", [{"type": "abs", "data": {"axis": "x", "value": vx}},
                          {"type": "abs", "data": {"axis": "y", "value": vy}}])
        time.sleep(0.5)
    for down in (True, False):
        q.events("tab0", [{"type": "btn", "data": {"down": down, "button": "left"}}])
        time.sleep(0.5)
    for k in KEYS:
        keys(q, k)
    time.sleep(3)
    q.call("screendump", filename=ppm)
    time.sleep(1)
    keys(q, END_KEY)
    print(f"[n12] input sent: the pointer to {PLACES}, a left click, keys {KEYS}, then F12; the screen in {ppm}")
    return 0


def cpio(root, init, module, out):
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

    def folders(path):
        parts = path.split("/")[:-1]
        for i in range(1, len(parts) + 1):
            d = "/".join(parts[:i])
            if d and d not in made:
                made.add(d)
                entry(d, 0o040755)

    for d in ("dev", "proc", "sys", "tmp", "bin"):
        made.add(d)
        entry(d, 0o040755)
    entry("dev/console", 0o020600, rdev=(5, 1))
    for top, _, names in sorted(os.walk(root)):
        for n in sorted(names):
            full = os.path.join(top, n)
            rel = os.path.relpath(full, root).replace(os.sep, "/")
            folders(rel)
            entry(rel, 0o100755, open(full, "rb").read())
    entry("bin/sh", 0o120777, b"/usr/bin/busybox")
    entry("init", 0o100755, open(init, "rb").read())
    entry(os.path.basename(module), 0o100644, open(module, "rb").read())
    entry("TRAILER!!!", 0)
    open(out, "wb").write(data)
    return 0


def ppm(path):
    """A P6 image: its header is four words, then one byte of space, then the pixels."""
    data = open(path, "rb").read()
    words, at = [], 0
    while len(words) < 4:
        while data[at:at + 1].isspace():
            at += 1
        start = at
        while not data[at:at + 1].isspace():
            at += 1
        words.append(data[start:at])
    w, h = int(words[1]), int(words[2])
    return w, h, data[at + 1:at + 1 + w * h * 3]


def lines(path):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("latin-1")
        if line.startswith("N12 "):
            out.append(line)
    return out


def compare(helix_log, linux_log, helix_ppm, linux_ppm):
    fine = True
    # Q1: the screens.
    same = os.path.exists(helix_ppm) and os.path.exists(linux_ppm) and open(helix_ppm, "rb").read() == open(linux_ppm, "rb").read()
    print(f"[n12] Q1: the screenshots of Hélix and Linux are the same, byte for byte: {'yes' if same else 'NO'}")
    fine &= same
    if os.path.exists(helix_ppm):
        w, h, px = ppm(helix_ppm)
        pointer = None
        for line in lines(helix_log):
            if "pointer at " in line:
                pointer = tuple(map(int, line.split("pointer at ")[1].split(",")))
        x0, y0, ww, wh = WINDOW
        checked = wrong = 0
        for y in range(y0, y0 + wh):
            for x in range(x0, x0 + ww):
                if pointer and pointer[0] <= x < pointer[0] + 11 and pointer[1] <= y < pointer[1] + 19:
                    continue  # the cursor, drawn over it
                lx, ly = x - x0, y - y0
                want = 0x66 if (lx + ly // 8 * 8) % 16 < 8 else 0xEE
                at = (y * w + x) * 3
                checked += 1
                wrong += px[at:at + 3] != bytes([want] * 3)
        print(f"[n12] Q1: wev's pattern in its window on Hélix's screen ({w}x{h}): {checked - wrong} of {checked} pixels as wev paints them ({'ok' if wrong == 0 else 'NO'})")
        fine &= wrong == 0 and checked > 0
    # Q2: what the server and the programs said.
    a, b = lines(helix_log), lines(linux_log)
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), None)
    same_lines = a == b and len(a) > 0
    print(f"[n12] Q2: the {len(a)} lines \"N12 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        i = first if first is not None else min(len(a), len(b))
        print(f"[n12]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
    fine &= same_lines
    wev = [l for l in a if l.startswith("N12 wev1: ")]
    print(f"[n12] Q2: wev said {len(wev)} lines; with the keys: {sum('utf8:' in l for l in wev)} with a character")
    return 0 if fine else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 1800)
    if len(sys.argv) == 6 and sys.argv[1] == "cpio":
        return cpio(*sys.argv[2:])
    if len(sys.argv) == 6 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
