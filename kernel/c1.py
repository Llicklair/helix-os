#!/usr/bin/env python3
"""ampliacion.md, C1: the host's side of kernel/c1.sh, with the standard library only.

  c1.py inject <qmp socket> <serial log> <screenshots prefix> [seconds]
      Each time the boot says "C1 shot N", takes the screenshot PREFIX-N.ppm through QEMU's QMP,
      and then sends the next step's input with the tablet, as a person with the mouse:
        after shot 1, the window below (wev) dragged by its title, 300 to the right and 250 down;
        after shot 2, a click on the other one's content (weston-simple-touch);
        after shot 3, a click on that one's close button.
      F11 after the first two, F12 after the last, and F12 again after shot 4: the steps wait
      for them (the end, for the last).
  c1.py compare <hélix serial> <linux serial> <hélix prefix> <linux prefix>
      C1.1 to C1.3: the four screenshots, byte for byte, the same on both; every line starting
      with "C1 " the same on both; and, on its own, in Hélix's screenshots, the frames where the
      windows are (their border and their title bar, with the focus and without it), the desktop
      around them, and what the taskbar and serve.py listed. Exits with 0 only if all are met.

Where the windows are comes from the steps' lines ("C1 helix-display: window wev at X,Y, WxH");
the frame's numbers and colors are helix-display's (wm.rs, deco.rs).
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, keys, ppm, wait_for  # noqa: E402
from n13 import click, pointer  # noqa: E402

TITLE, BUTTON_W = 28, 36
BAR_FOCUS, BAR_BLUR = 0x1D2735, 0x121821
EDGE_FOCUS, EDGE_BLUR = 0x4FC3A1, 0x2D3644
GROUND = 0x04070C
MOVE = (300, 250)


def c1_lines(path):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith("C1 "):
            out.append(line)
    return out


def where(lines):
    """The screen's size, and each program's window (x, y, w, h) as it was placed."""
    size, wins = None, {}
    for line in lines:
        if "helix-display: ready on" in line and "the screen " in line:
            size = tuple(map(int, line.split("the screen ")[1].split(",")[0].strip().split("x")))
        if "helix-display: window " in line and " at " in line:
            name = line.split("helix-display: window ")[1].split(" at ")[0]
            at, wh = line.split(" at ")[1].split(", ")
            x, y = map(int, at.split(","))
            w, h = map(int, wh.split("x"))
            wins.setdefault(name, (x, y, w, h))
    return size, wins


def places(wins):
    """Where the input goes: wev's title, simple-touch's content and its close button."""
    wx, wy, _, _ = wins["wev"]
    sx, sy, sw, _ = wins["simple-touch"]
    start = (wx + 100, wy - TITLE // 2)
    return {"title": start, "to": (start[0] + MOVE[0], start[1] + MOVE[1]), "content": (sx + 20, sy + 20),
            "close": (sx + sw - BUTTON_W // 2, sy - TITLE // 2)}


def drag(q, size, a, b, steps=6):
    pointer(q, size, *a)
    q.events("tab0", [{"type": "btn", "data": {"down": True, "button": "left"}}])
    time.sleep(0.3)
    for i in range(1, steps + 1):
        pointer(q, size, a[0] + (b[0] - a[0]) * i // steps, a[1] + (b[1] - a[1]) * i // steps)
    q.events("tab0", [{"type": "btn", "data": {"down": False, "button": "left"}}])
    time.sleep(0.5)


def inject(qmp, serial, prefix, seconds=7200):
    q = Qmp(qmp)
    end = time.time() + seconds
    at = None
    for n in (1, 2, 3, 4):
        said = None
        while time.time() < end and not said:
            said = wait_for(serial, f"C1 shot {n}", 5) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1)
        if not said or not said.startswith("C1 shot"):
            print(f"[c1] the boot never said \"C1 shot {n}\" ({said or 'it did not end either'})")
            return 1
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        time.sleep(1)
        if n == 1:
            size, wins = where(c1_lines(serial))
            if not size or "wev" not in wins or "simple-touch" not in wins:
                print(f"[c1] the boot did not say where its screen and its windows are ({size}, {wins})")
                return 1
            at = places(wins)
            drag(q, size, at["title"], at["to"])
            keys(q, ["f11"])
            print(f"[c1] shot 1 taken; wev dragged by its title from {at['title']} to {at['to']}, F11")
        elif n == 2:
            pointer(q, size, *at["content"])
            click(q)
            time.sleep(0.5)
            keys(q, ["f11"])
            print(f"[c1] shot 2 taken; a click on simple-touch at {at['content']}, F11")
        elif n == 3:
            pointer(q, size, *at["close"])
            click(q)
            time.sleep(1)
            keys(q, ["f12"])
            print(f"[c1] shot 3 taken; a click on simple-touch's close button at {at['close']}, F12")
        else:
            keys(q, ["f12"])
            print(f"[c1] shot 4 taken ({prefix}-4.ppm), F12")
    return 0


def pixel(shot, x, y):
    w, h, px = shot
    if not (0 <= x < w and 0 <= y < h):
        return None
    at = (y * w + x) * 3
    return px[at] << 16 | px[at + 1] << 8 | px[at + 2]


def steps(lines):
    """The lines of each step: those before "C1 shot 1", between it and "C1 shot 2"..."""
    out, cur = [], []
    for line in lines:
        if line.startswith("C1 shot "):
            out.append(cur)
            cur = []
        else:
            cur.append(line)
    out.append(cur)
    return out


def listed(step):
    """What serve.py's GET /windows said in a step, and the kiosk's taskbar."""
    windows, taskbar = None, None
    for line in step:
        if line.startswith("C1 windows: "):
            try:
                windows = json.loads(line[len("C1 windows: "):])
            except ValueError:
                windows = None
        if "settled; windows:" in line:
            taskbar = line.split("; taskbar: ")[1] if "; taskbar: " in line else ""
    return windows, taskbar


def compare(helix_log, linux_log, helix_prefix, linux_prefix):
    fine = True
    a, b = c1_lines(helix_log), c1_lines(linux_log)
    same_lines = a == b and len(a) > 0
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    print(f"[c1] the {len(a)} lines \"C1 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        print(f"[c1]   first difference, line {first + 1}: Hélix {a[first] if first < len(a) else '(none)'!r}, "
              f"Linux {b[first] if first < len(b) else '(none)'!r}")
    shots_same = []
    for n in (1, 2, 3, 4):
        h, l = f"{helix_prefix}-{n}.ppm", f"{linux_prefix}-{n}.ppm"
        shots_same.append(os.path.exists(h) and os.path.exists(l) and open(h, "rb").read() == open(l, "rb").read())
    print(f"[c1] the four screenshots, the same byte for byte: {['yes' if s else 'NO' for s in shots_same]}")
    size, wins = where(a)
    if not size or "wev" not in wins or "simple-touch" not in wins or not all(os.path.exists(f"{helix_prefix}-{n}.ppm") for n in (1, 2, 3, 4)):
        print(f"[c1] C1.1 to C1.3: NO (no screen, windows or screenshots: {size}, {wins})")
        return 1
    shot = {n: ppm(f"{helix_prefix}-{n}.ppm") for n in (1, 2, 3, 4)}
    wx, wy, ww, wh = wins["wev"]
    sx, sy, sw, sh = wins["simple-touch"]
    mx, my = wx + MOVE[0], wy + MOVE[1]
    # The points looked at: each window's left border and its title bar, away from the other
    # window (simple-touch is half transparent: nothing of wev is looked at under it), from the
    # cursor, from the title's letters and from the bars of the desktop.
    wev_edge, wev_bar = (wx - 1, wy + 150), (wx + 5, wy - 20)
    st_edge, st_bar = (sx - 1, sy + 150), (sx + 5, sy - 20)
    moved_edge, moved_bar = (mx - 1, sy + sh + 31), (mx + 5, my - 20)
    p = lambda n, at: pixel(shot[n], *at)  # noqa: E731
    desktop = [p(1, (size[0] - 100, size[1] // 2)), p(1, (size[0] // 2, size[1] - 30))]
    per_step = steps(a)
    w1, bar1 = listed(per_step[0]) if per_step else (None, None)
    step4 = per_step[3] if len(per_step) > 3 else []
    w4, bar4 = listed(step4)
    names = lambda w: sorted(x.get("name") for x in (w or {}).get("windows", []))  # noqa: E731

    c11 = (shots_same[0] and p(1, wev_edge) == EDGE_BLUR and p(1, wev_bar) == BAR_BLUR and p(1, st_edge) == EDGE_FOCUS
           and p(1, st_bar) == BAR_FOCUS and all(d is not None and d != GROUND for d in desktop)
           and sum('"ok": true' in l for l in per_step[0] if l.startswith("C1 launch ")) == 2)
    print(f"[c1] C1.1, two programs, two windows, with their frame, over the desktop: {'yes' if c11 else 'NO'} "
          f"(wev's border {p(1, wev_edge):06x} and bar {p(1, wev_bar):06x}, without the focus; simple-touch's "
          f"{p(1, st_edge):06x} and {p(1, st_bar):06x}, with it; the desktop around them {[f'{d:06x}' for d in desktop if d is not None]})")
    moved = p(2, moved_edge) == EDGE_FOCUS and p(2, moved_bar) == BAR_FOCUS and p(2, wev_bar) not in (BAR_FOCUS, BAR_BLUR) \
        and p(2, st_edge) == EDGE_BLUR
    focused = p(3, st_edge) == EDGE_FOCUS and p(3, st_bar) == BAR_FOCUS and p(3, moved_edge) == EDGE_BLUR
    closed = p(4, st_bar) not in (BAR_FOCUS, BAR_BLUR) and p(4, moved_edge) == EDGE_FOCUS \
        and "C1 list: window 2 normal focused wev wev" in step4
    c12 = all(shots_same[1:]) and moved and focused and closed
    print(f"[c1] C1.2, moved, focused and closed with QMP's mouse, the screenshots the same: {'yes' if c12 else 'NO'} "
          f"(moved, with the focus: {moved}; the other one, focused: {focused}; closed, the focus back to wev: {closed})")
    c13 = (names(w1) == ["Eventos de Wayland", "Prueba de toque"] and bar1 == "simple-touch, wev"
           and names(w4) == ["Eventos de Wayland"] and bar4 == "wev" and same_lines)
    print(f"[c1] C1.3, the taskbar lists them (serve.py), on both: {'yes' if c13 else 'NO'} "
          f"(serve.py: {names(w1)}, then {names(w4)}; the taskbar: {bar1!r}, then {bar4!r})")
    fine &= same_lines and c11 and c12 and c13
    return 0 if fine else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 7200)
    if len(sys.argv) == 6 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
