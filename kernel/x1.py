#!/usr/bin/env python3
"""ampliacion.md, X1: the host's side of kernel/x1.sh, with the standard library only.

  x1.py inject <qmp socket> <serial log> <screenshots prefix> [seconds]
      Each time the boot says "X1 shot N", takes the screenshot PREFIX-N.ppm through QEMU's QMP,
      and then sends the next step's input with the tablet and the keyboard, as a person:
        after shot 1, a click on xterm's content, and `echo hola > ~/x1.txt` and Enter typed;
        after shot 2, xterm dragged by its title, 300 to the right and 250 down;
        after shot 3, a click on xeyes' content;
        after shot 4, a click on xeyes' close button;
        after shot 5, nothing (the boot opens xev);
        after shot 6, the pointer into xev, a click, and h, o, l, a.
      F11 after the first four, F12 after the last: the steps wait for them.
  x1.py compare <hélix serial> <linux serial> <hélix prefix> <linux prefix>
      X1.1 to X1.4: the six screenshots, byte for byte, the same on both; every line starting
      with "X1 " the same on both; and, on its own, in Hélix's screenshots, the frames of the X
      windows (their border and their title bar, with the focus and without it), and what the
      steps said: each X server's windows, how many Xwayland ran, the file xterm wrote, the
      window manager's WM_DELETE_WINDOW, and xev's events. Exits with 0 only if all are met.

Where the windows are comes from the steps' lines ("X1 helix-display: window XTerm at X,Y, WxH");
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
FRAME = (BAR_FOCUS, BAR_BLUR, EDGE_FOCUS, EDGE_BLUR)
MOVE = (300, 250)
SHOTS = (1, 2, 3, 4, 5, 6)
TYPED = "echo hola > ~/x1.txt\n"
QCODES = {" ": "spc", ".": "dot", "/": "slash", "\n": "ret"}
SHIFTED = {">": "dot", "~": "grave_accent"}


def x1_lines(path):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith("X1 "):
            out.append(line)
    return out


def where(lines):
    """The screen's size, and each window (x, y, w, h) as it was first placed, by its app id."""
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
    """Where the input goes: xterm's content and title, xeyes' content and close button."""
    wx, wy, _, _ = wins["XTerm"]
    ex, ey, ew, eh = wins["XEyes"]
    title = (wx + 300, wy - TITLE // 2)
    return {"xterm": (wx + 300, wy + 200), "title": title, "to": (title[0] + MOVE[0], title[1] + MOVE[1]),
            "xeyes": (ex + ew // 2, ey + eh // 2), "close": (ex + ew - BUTTON_W // 2, ey - TITLE // 2)}


def drag(q, size, a, b, steps=6):
    pointer(q, size, *a)
    q.events("tab0", [{"type": "btn", "data": {"down": True, "button": "left"}}])
    time.sleep(0.3)
    for i in range(1, steps + 1):
        pointer(q, size, a[0] + (b[0] - a[0]) * i // steps, a[1] + (b[1] - a[1]) * i // steps)
    q.events("tab0", [{"type": "btn", "data": {"down": False, "button": "left"}}])
    time.sleep(0.5)


def type_text(q, text):
    for ch in text:
        if ch in SHIFTED:
            keys(q, ["shift", SHIFTED[ch]])
        else:
            keys(q, [QCODES.get(ch, ch)])


def inject(qmp, serial, prefix, seconds=7200):
    q = Qmp(qmp)
    end = time.time() + seconds
    at, size = None, None
    for n in SHOTS:
        said = None
        while time.time() < end and not said:
            said = wait_for(serial, f"X1 shot {n}", 5) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1) or wait_for(serial, "HELIX-X1-LINUX: done", 0.1) \
                or wait_for(serial, "Kernel panic", 0.1)
        if not said or not said.startswith("X1 shot"):
            print(f"[x1] the boot never said \"X1 shot {n}\" ({said or 'it did not end either'})")
            return 1
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        time.sleep(1)
        if n == 1:
            size, wins = where(x1_lines(serial))
            if not size or "XTerm" not in wins or "XEyes" not in wins:
                print(f"[x1] the boot did not say where its screen and its windows are ({size}, {wins})")
                return 1
            at = places(wins)
            pointer(q, size, *at["xterm"])
            click(q)
            time.sleep(1)
            type_text(q, TYPED)
            keys(q, ["f11"])
            print(f"[x1] shot 1 taken; a click on xterm at {at['xterm']}, {TYPED!r} typed, F11")
        elif n == 2:
            drag(q, size, at["title"], at["to"])
            keys(q, ["f11"])
            print(f"[x1] shot 2 taken; xterm dragged by its title from {at['title']} to {at['to']}, F11")
        elif n == 3:
            pointer(q, size, *at["xeyes"])
            click(q)
            time.sleep(0.5)
            keys(q, ["f11"])
            print(f"[x1] shot 3 taken; a click on xeyes at {at['xeyes']}, F11")
        elif n == 4:
            pointer(q, size, *at["close"])
            click(q)
            time.sleep(1)
            keys(q, ["f11"])
            print(f"[x1] shot 4 taken; a click on xeyes' close button at {at['close']}, F11")
        elif n == 5:
            print("[x1] shot 5 taken; the boot opens xev")
        else:
            _, wins = where(x1_lines(serial))
            vx, vy, _, _ = wins.get("xev", (0, 0, 0, 0))
            pointer(q, size, vx + 40, vy + 40)
            pointer(q, size, vx + 60, vy + 50)
            click(q)
            time.sleep(0.5)
            type_text(q, "hola")
            time.sleep(1)
            keys(q, ["f12"])
            print(f"[x1] shot 6 taken; the pointer into xev (at {vx},{vy}), a click, h o l a, F12")
    return 0


def pixel(shot, x, y):
    w, h, px = shot
    if not (0 <= x < w and 0 <= y < h):
        return None
    at = (y * w + x) * 3
    return px[at] << 16 | px[at + 1] << 8 | px[at + 2]


def steps(lines):
    """The lines of each step: those before "X1 shot 1", between it and "X1 shot 2"..."""
    out, cur = [], []
    for line in lines:
        if line.startswith("X1 shot "):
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
        if line.startswith("X1 windows: "):
            try:
                windows = json.loads(line[len("X1 windows: "):])
            except ValueError:
                windows = None
        if "settled; windows:" in line:
            taskbar = line.split("; taskbar: ")[1] if "; taskbar: " in line else ""
    return windows, taskbar


def xev_events(lines):
    """xev's events, by their first line's name, and the keysyms of its KeyPress events."""
    names, keysyms, block = [], [], []
    for line in [ln[len("X1 xev: "):] for ln in lines if ln.startswith("X1 xev: ")] + [""]:
        if line and not line.startswith(" "):
            if block:
                names.append(block[0].split(" ")[0])
            block = [line]
        elif line:
            block.append(line)
            if block[0].startswith("KeyPress event") and "(keysym " in line:
                keysyms.append(line.split("(keysym ")[1].split(")")[0].split(", ")[-1])
    if block:
        names.append(block[0].split(" ")[0])
    return names, keysyms


def compare(helix_log, linux_log, helix_prefix, linux_prefix):
    a, b = x1_lines(helix_log), x1_lines(linux_log)
    same_lines = a == b and len(a) > 0
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    print(f"[x1] the {len(a)} lines \"X1 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        print(f"[x1]   first difference, line {first + 1}: Hélix {a[first] if first < len(a) else '(none)'!r}, "
              f"Linux {b[first] if first < len(b) else '(none)'!r}")
    shots_same = []
    for n in SHOTS:
        h, l = f"{helix_prefix}-{n}.ppm", f"{linux_prefix}-{n}.ppm"
        shots_same.append(os.path.exists(h) and os.path.exists(l) and open(h, "rb").read() == open(l, "rb").read())
    print(f"[x1] the six screenshots, the same byte for byte: {['yes' if s else 'NO' for s in shots_same]}")
    size, wins = where(a)
    if not size or not all(k in wins for k in ("XTerm", "XEyes", "xev")) \
            or not all(os.path.exists(f"{helix_prefix}-{n}.ppm") for n in SHOTS):
        print(f"[x1] X1.1 to X1.4: NO (no screen, windows or screenshots: {size}, {wins})")
        return 1
    shot = {n: ppm(f"{helix_prefix}-{n}.ppm") for n in SHOTS}
    p = lambda n, at: pixel(shot[n], *at)  # noqa: E731
    wx, wy, ww, wh = wins["XTerm"]
    ex, ey, ew, eh = wins["XEyes"]
    vx, vy, _, _ = wins["xev"]
    mx, my = wx + MOVE[0], wy + MOVE[1]
    # The points looked at: each window's left border and its title bar, away from the other
    # windows, from the cursor and from the title's letters.
    xterm_edge, xterm_bar = (wx - 1, wy + 150), (wx + 300, wy - 20)
    xeyes_edge, xeyes_bar = (ex - 1, ey + 50), (ex + 5, ey - 20)
    moved_edge, moved_bar = (mx - 1, my + 150), (mx + 5, my - 20)
    per = steps(a)
    while len(per) < 8:
        per.append([])
    start, typed, moved, focused, closed, xev, events = per[0], per[1], per[2], per[3], per[4], per[5], per[6]
    w1, bar1 = listed(start)
    w5, bar5 = listed(closed)
    names = lambda w: sorted(x.get("name") for x in (w or {}).get("windows", []))  # noqa: E731
    launched = [ln for ln in start if ln.startswith("X1 launch ")]
    ok = lambda step, text: any(text in ln for ln in step)  # noqa: E731

    c11 = (shots_same[0] and p(1, xterm_edge) == EDGE_BLUR and p(1, xterm_bar) == BAR_BLUR
           and p(1, xeyes_edge) == EDGE_FOCUS and p(1, xeyes_bar) == BAR_FOCUS
           and len(launched) == 2 and all('"ok": true' in ln for ln in launched)
           and '"x11": ":1"' in launched[0] and '"x11": ":2"' in launched[1]
           and names(w1) == ["Ojos", "XTerm"] and bar1 == "xeyes, xterm")
    print(f"[x1] X1.1, xterm and xeyes in their windows with their frame, and on the taskbar: {'yes' if c11 else 'NO'} "
          f"(xterm's border {p(1, xterm_edge):06x} and bar {p(1, xterm_bar):06x}, without the focus; xeyes' "
          f"{p(1, xeyes_edge):06x} and {p(1, xeyes_bar):06x}, with it; serve.py: {names(w1)}; the taskbar: {bar1!r}; "
          f"{len(launched)} launched)")

    evnames, keysyms = xev_events(events)
    # F12 is the harness's own: it says the input ended.
    keysyms = [k for k in keysyms if k not in ("F11", "F12")]
    c12 = (shots_same[1] and shots_same[5] and ok(typed, "X1 x1.txt: hola") and p(2, xterm_edge) == EDGE_FOCUS
           and keysyms == ["h", "o", "l", "a"] and "ButtonPress" in evnames and "ButtonRelease" in evnames
           and "MotionNotify" in evnames and same_lines)
    print(f"[x1] X1.2, the input: {'yes' if c12 else 'NO'} (xterm wrote {[ln for ln in typed if 'x1.txt' in ln]}; "
          f"xev's keys {keysyms}, {len(evnames)} events: {sorted(set(evnames))}; the same on both: {same_lines})")

    moved_ok = p(3, moved_edge) == EDGE_FOCUS and p(3, moved_bar) == BAR_FOCUS and p(3, xterm_bar) not in FRAME[:2] \
        and p(3, xeyes_edge) == EDGE_BLUR and ok(moved, f"X1 xterm on :1: Absolute upper-left X:  {mx}") \
        and ok(moved, f"X1 xterm on :1: Absolute upper-left Y:  {my}")
    focus_ok = p(4, xeyes_edge) == EDGE_FOCUS and p(4, xeyes_bar) == BAR_FOCUS and p(4, moved_edge) == EDGE_BLUR
    close_ok = (p(5, xeyes_bar) not in FRAME[:2] and p(5, moved_edge) == EDGE_FOCUS
                and ok(closed, "x11: :2 asked XEyes to close (WM_DELETE_WINDOW)") and ok(closed, "x11: :2 gone")
                and ok(closed, "X1 Xwayland running: 1") and ok(closed, "X1 /tmp/.X11-unix: X1 ")
                and names(w5) == ["XTerm"] and bar5 == "xterm")
    c13 = all(shots_same[2:5]) and moved_ok and focus_ok and close_ok
    print(f"[x1] X1.3, moved, focused and closed with QMP's mouse, the screenshots the same: {'yes' if c13 else 'NO'} "
          f"(moved, with the focus, and X11 told where: {moved_ok}; xeyes focused: {focus_ok}; closed by "
          f"WM_DELETE_WINDOW, its Xwayland gone: {close_ok})")

    t1 = [ln for ln in start if ln.startswith("X1 xwininfo :1: ")]
    t2 = [ln for ln in start if ln.startswith("X1 xwininfo :2: ")]
    alone = any('"XTerm"' in ln for ln in t1) and not any('"XEyes"' in ln for ln in t1) \
        and any('"XEyes"' in ln for ln in t2) and not any('"XTerm"' in ln for ln in t2)
    c14 = alone and ok(start, "X1 Xwayland running: 2") and same_lines
    print(f"[x1] X1.4, each its own: {'yes' if c14 else 'NO'} (xterm's window only on :1 and xeyes' only on :2: {alone}; "
          f"two Xwayland: {ok(start, 'X1 Xwayland running: 2')})")
    shown = p(6, (vx - 1, vy + 50)) == EDGE_FOCUS
    print(f"[x1] xev in its window, with the focus (shot 6): {'yes' if shown else 'NO'}")
    fine = same_lines and all(shots_same) and c11 and c12 and c13 and c14 and shown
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
