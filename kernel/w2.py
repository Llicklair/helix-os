#!/usr/bin/env python3
"""ampliacion.md, W2: the host's side of kernel/w2.sh, with the standard library only.

  w2.py inject <qmp socket> <serial log> <screenshots prefix> [seconds]
      Each time the boot says "W2 shot N", takes the screenshot PREFIX-N.ppm through QEMU's QMP,
      and then sends that step's input with the keyboard and the tablet, as a person:
        after shot 1 (the Notepad), "hola" and Ctrl+S;
        after shot 2 (its "Save as"), "hola.txt" and Enter;
        after shot 3 (saved), Alt+F4 (it closes), and the pointer away, to a corner;
        after shot 4 (the test program), a click at (50, 50) of its client area, and the key h;
        after shot 5, a click on the close button of its title bar (Wine's).
      F11 after each but the last, F12 after the last, and F12 again after shot 6: the steps wait
      for them (the end, for the last).
  w2.py rehearse <fifo> <screen file> <steps log> <screenshots prefix> [seconds]
      The same input without QEMU (the steps run in a container, not booted): to helix-display's
      HELIX_DISPLAY_INPUT FIFO, and the screenshots from its HELIX_DISPLAY_FB_FILE (1280x800).
  w2.py compare <hélix serial> <linux serial> <hélix prefix> <linux prefix>
      W2.1 to W2.3: every line starting with "W2 " the same on both; the test program's window in
      screenshot 4, cut where helix-display says it is, the same byte for byte on both; and, on
      its own, in Hélix's, its blue rectangle, and no frame of helix-display's around it (the
      frame is Wine's). Exits with 0 only if all are met.

Where to click comes from the steps' lines: helix-display's "window helix-windows-check at X,Y,
WxH", and the program's own "client: WxH at DX,DY" and "close: DX,DY" (inside its window).
"""
import os
import re
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, ppm, wait_for  # noqa: E402
from n13 import click, pointer  # noqa: E402

GROUND = 0x04070C
BLUE = 0x3366CC
QCODE = {".": "dot"}


def w2_lines(path):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith("W2 "):
            out.append(line)
    return out


def press(q, names, hold=0.05):
    """A key, or a chord: down in order, up the other way round, quickly (Wine repeats a key it
    sees held down for longer than 600 ms)."""
    for name in names:
        q.events("kbd0", [{"type": "key", "data": {"down": True, "key": {"type": "qcode", "data": name}}}])
        time.sleep(hold)
    for name in reversed(names):
        q.events("kbd0", [{"type": "key", "data": {"down": False, "key": {"type": "qcode", "data": name}}}])
        time.sleep(hold)
    time.sleep(0.5)


def type_text(q, text):
    for ch in text:
        press(q, [QCODE.get(ch, ch)])


def screen(lines):
    for line in lines:
        m = re.search(r"helix-display: ready on .*the screen (\d+)x(\d+)", line)
        if m:
            return int(m.group(1)), int(m.group(2))
    return None


def window(lines, app):
    """The first place helix-display gave a window of `app`: (x, y, w, h)."""
    for line in lines:
        m = re.search(rf"helix-display: window {re.escape(app)} at (-?\d+),(-?\d+), (\d+)x(\d+)", line)
        if m:
            return tuple(int(v) for v in m.groups())
    return None


def program_places(lines):
    """Where the test program's input goes, on the screen: its client area's (50, 50), and the
    middle of its close button."""
    at = window(lines, "helix-windows-check")
    client = next((re.search(r"client: \d+x\d+ at (\d+),(\d+)", l) for l in lines if "W2 program: client:" in l), None)
    close = next((re.search(r"close: (\d+),(\d+)", l) for l in lines if "W2 program: close:" in l), None)
    if not (at and client and close):
        return None
    x, y = at[0], at[1]
    cx, cy = (int(v) for v in client.groups())
    bx, by = (int(v) for v in close.groups())
    return {"content": (x + cx + 50, y + cy + 50), "close": (x + bx, y + by)}


class Fifo:
    """What inject() asks of QMP, done on helix-display's test FIFO and screen file instead."""

    CODES = {"h": 35, "o": 24, "l": 38, "a": 30, "s": 31, "t": 20, "x": 45, "dot": 52, "ret": 28,
             "ctrl": 29, "alt": 56, "f4": 62, "f11": 87, "f12": 88}

    def __init__(self, fifo, fb, size=(1280, 800)):
        # Read and write: it does not wait for helix-display to open it.
        self.out = os.fdopen(os.open(fifo, os.O_RDWR), "wb", buffering=0)
        self.fb, self.size = fb, size

    def ev(self, kind, code, value):
        self.out.write(struct.pack("<qqHHi", 0, 0, kind, code, value))

    def events(self, device, events):
        for e in events:
            d = e["data"]
            if e["type"] == "key":
                self.ev(1, self.CODES[d["key"]["data"]], 1 if d["down"] else 0)
            elif e["type"] == "btn":
                self.ev(1, 0x110, 1 if d["down"] else 0)
            elif e["type"] == "abs":
                self.ev(3, 0 if d["axis"] == "x" else 1, d["value"])
        self.ev(0, 0, 0)

    def call(self, command, filename=None):
        w, h = self.size
        raw = open(self.fb, "rb").read()
        rgb = bytearray(w * h * 3)
        rgb[0::3], rgb[1::3], rgb[2::3] = raw[2:w * h * 4:4], raw[1:w * h * 4:4], raw[0:w * h * 4:4]
        with open(filename, "wb") as f:
            f.write(b"P6\n%d %d\n255\n" % (w, h) + bytes(rgb))


def inject(qmp, serial, prefix, seconds=7200):
    q = qmp if isinstance(qmp, Fifo) else Qmp(qmp)
    end = time.time() + seconds
    size = None
    for n in (1, 2, 3, 4, 5, 6):
        said = None
        while time.time() < end and not said:
            said = wait_for(serial, f"W2 shot {n}", 5) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1) or wait_for(serial, "HELIX-W2-LINUX: done", 0.1)
        if not said or not said.startswith("W2 shot"):
            print(f"[w2] the boot never said \"W2 shot {n}\" ({said or 'it did not end either'})")
            return 1
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        time.sleep(1)
        lines = w2_lines(serial)
        size = size or screen(lines)
        if not size:
            print("[w2] the boot did not say its screen")
            return 1
        if n == 1:
            type_text(q, "hola")
            press(q, ["ctrl", "s"])
            press(q, ["f11"])
            print("[w2] shot 1 taken; \"hola\" and Ctrl+S, F11")
        elif n == 2:
            type_text(q, "hola.txt")
            press(q, ["ret"])
            press(q, ["f11"])
            print("[w2] shot 2 taken; \"hola.txt\" and Enter, F11")
        elif n == 3:
            press(q, ["alt", "f4"])
            pointer(q, size, size[0] - 10, size[1] - 10)
            press(q, ["f11"])
            print("[w2] shot 3 taken; Alt+F4, the pointer to a corner, F11")
        elif n == 4:
            at = program_places(lines)
            if not at:
                print("[w2] the boot did not say where the test program is")
                return 1
            pointer(q, size, *at["content"])
            click(q)
            time.sleep(1)
            press(q, ["h"])
            pointer(q, size, size[0] - 10, size[1] - 10)
            press(q, ["f11"])
            print(f"[w2] shot 4 taken; a click at {at['content']} and h, F11")
        elif n == 5:
            at = program_places(lines)
            pointer(q, size, *at["close"])
            click(q)
            time.sleep(1)
            pointer(q, size, size[0] - 10, size[1] - 10)
            press(q, ["f12"])
            print(f"[w2] shot 5 taken; a click on its close button at {at['close']}, F12")
        else:
            press(q, ["f12"])
            print(f"[w2] shot 6 taken ({prefix}-6.ppm), F12")
    return 0


def cut(shot, rect):
    """The pixels of rect (x, y, w, h) of a screenshot, as bytes."""
    w, h, px = shot
    x0, y0, cw, ch = rect
    if x0 < 0 or y0 < 0 or x0 + cw > w or y0 + ch > h:
        return None
    return b"".join(px[((y0 + j) * w + x0) * 3:((y0 + j) * w + x0 + cw) * 3] for j in range(ch))


def pixel(shot, x, y):
    w, h, px = shot
    if not (0 <= x < w and 0 <= y < h):
        return None
    at = (y * w + x) * 3
    return px[at] << 16 | px[at + 1] << 8 | px[at + 2]


def compare(helix_log, linux_log, helix_prefix, linux_prefix):
    a, b = w2_lines(helix_log), w2_lines(linux_log)
    same_lines = a == b and len(a) > 0
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    print(f"[w2] the {len(a)} lines \"W2 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        print(f"[w2]   first difference, line {first + 1}: Hélix {a[first] if first < len(a) else '(none)'!r}, "
              f"Linux {b[first] if first < len(b) else '(none)'!r}")
    rect = window(a, "helix-windows-check")
    h4, l4 = f"{helix_prefix}-4.ppm", f"{linux_prefix}-4.ppm"
    if not rect or not os.path.exists(h4) or not os.path.exists(l4):
        print(f"[w2] W2.1 to W2.3: NO (no window or no screenshots: {rect}, {os.path.exists(h4)}, {os.path.exists(l4)})")
        return 1
    hs, ls = ppm(h4), ppm(l4)
    window_same = cut(hs, rect) is not None and cut(hs, rect) == cut(ls, rect)
    x, y, w, h = rect
    client = next((re.search(r"client: \d+x\d+ at (\d+),(\d+)", l) for l in a if "W2 program: client:" in l), None)
    cx, cy = (int(v) for v in client.groups()) if client else (0, 0)
    blue = pixel(hs, x + cx + 100, y + cy + 70)
    above = pixel(hs, x + 10, y - 10)
    print(f"[w2] the test program's window ({w}x{h} at {x},{y}) in screenshot 4, the same byte for byte: "
          f"{'yes' if window_same else 'NO'}; in Hélix's, its rectangle #{blue:06x} and above it #{above:06x} "
          f"(helix-display's ground, no frame of its own)")
    w21 = "W2 hola.txt: 4 bytes: hola" in a and any(l.startswith("W2 helix-display: window helix-notepad at") for l in a)
    print(f"[w2] W2.1, the Notepad from Inicio, \"hola\" saved in Documentos/hola.txt: {'yes' if w21 and same_lines else 'NO'}")
    events = [l for l in a if l.startswith("W2 program: WM_")]
    w22 = events[:3] == ["W2 program: WM_LBUTTONDOWN 50,50", "W2 program: WM_KEYDOWN 0x48", "W2 program: WM_CHAR 'h' U+0068"] \
        and window_same and blue == BLUE and above == GROUND
    print(f"[w2] W2.2, our own window of Win32, its lines and its screenshot the same on both: "
          f"{'yes' if w22 and same_lines else 'NO'} ({events[:3]})")
    w23 = "W2 program: WM_CLOSE" in a and "W2 program: helix-wine: windows-check ended with 0" in a \
        and "W2 W2.3: only wineserver was left, and it went by itself" in a
    print(f"[w2] W2.3, closed with its frame's button: WM_CLOSE, exit 0, and only wineserver left, which went: "
          f"{'yes' if w23 and same_lines else 'NO'}")
    return 0 if same_lines and w21 and w22 and w23 else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 7200)
    if len(sys.argv) >= 6 and sys.argv[1] == "rehearse":
        return inject(Fifo(sys.argv[2], sys.argv[3]), sys.argv[4], sys.argv[5], int(sys.argv[6]) if len(sys.argv) > 6 else 7200)
    if len(sys.argv) == 6 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
