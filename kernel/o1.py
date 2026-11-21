#!/usr/bin/env python3
"""ampliacion.md, O1: the host's side of kernel/o1.sh, with the standard library only.

  o1.py inject <qmp socket> <serial log> <screenshots prefix> [seconds]
      As a person with the keyboard and the mouse, through QEMU's QMP: each time the boot says
      "O1 ready N" it sends that step's input, and each time it says "O1 shot N" it takes the
      screenshot PREFIX-N.ppm and then sends the next step's input. Each input ends with Scroll
      Lock, the last with Pause (kernel/o1-steps.sh waits for them):
        ready 1: 12*34 and Enter, in the calculator;
        shot 1:  Ctrl+C (the calculator copies what it shows);
        ready 2: hola and Ctrl+S, in the editor;
        ready 3: Ctrl+A, o1.txt and Enter, in the save dialog;
        shot 2:  a click on the calculator's header, Ctrl+C; a click in the editor's text, Ctrl+A,
                 Ctrl+V and Ctrl+S;
        shot 3:  Ctrl+A and Ctrl+C in the editor; a click in the desktop's quick note, Ctrl+V;
        shot 4:  Pause.
  o1.py compare <hélix serial> <linux serial> <hélix prefix> <linux prefix>
      O1.1 to O1.4: the four screenshots, byte for byte, the same on both; every line starting
      with "O1 " the same on both; and, on its own, what those lines say: the calculator's copy
      (408), ~/o1.txt (hola, then 408, the person's), the quick note (408), the bus's folder and
      socket (helix's, 0700), both programs on the bus, and ana refused (EACCES). Exits with 0
      only if all are met.

Where the windows are comes from the steps' lines ("O1 helix-display: window APP at X,Y, WxH");
the quick note is where n13.py clicks it.
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, keys, ppm, wait_for  # noqa: E402
from n13 import click, places, pointer  # noqa: E402

DONE = ["scroll_lock"]
END = ["pause"]
# Seconds between the parts of an input (a click, then keys): under emulation, as n13.py's.
PAUSE = 4
# A screenshot waits for two the same, this many seconds apart, at most this many times.
STILL_S = 10
STILL_TRIES = 12
# The editor's saving bar, in rows from the top of its window: its 2 pixels and their shadow.
BAR = (44, 52)


def o1_lines(path):
    """The lines "O1 ...", but how many input devices helix-display found, which is not compared
    (as C1: Linux has the machine's PS/2 keyboard and mouse besides)."""
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith("O1 "):
            out.append(re.sub(r", [0-9]+ input device\(s\)", "", line))
    return out


def where(lines):
    """The screen's size, and each window (x, y, w, h) as it was placed, by its app_id."""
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


def still(q, path, every=STILL_S, most=STILL_TRIES):
    """The screenshot at `path`, once the screen stays still: two screenshots `every` seconds
    apart, the same byte for byte (GTK 4 and WebKit paint on the CPU, under emulation: what they
    animate, such as the editor's bar while it saves, ends later or sooner). At most `most` times;
    then the last one, as it is."""
    q.call("screendump", filename=path)
    time.sleep(1)
    for _ in range(most):
        time.sleep(every)
        q.call("screendump", filename=path + ".next")
        time.sleep(1)
        same = open(path, "rb").read() == open(path + ".next", "rb").read()
        os.replace(path + ".next", path)
        if same:
            return True
    print(f"[o1] the screen did not stay still for {every} s in {most} tries: {path} as it was last")
    return False


def panicked(serial):
    """Linux's "Kernel panic" line, if it said one (QEMU has gone: nothing more will come)."""
    try:
        data = open(serial, "rb").read()
    except OSError:
        return None
    at = data.find(b"Kernel panic")
    return data[at:data.find(b"\n", at)].decode("latin-1") if at >= 0 else None


def typed(q, text):
    """Keys for a text: one at a time, Shift for *."""
    names = {"*": ["shift", "8"], ".": ["dot"]}
    for ch in text:
        keys(q, names.get(ch, [ch]))


def inject(qmp, serial, prefix, seconds=7200):
    q = Qmp(qmp)
    end = time.time() + seconds
    order = [("ready", 1), ("shot", 1), ("ready", 2), ("ready", 3), ("shot", 2), ("shot", 3), ("shot", 4)]
    for kind, n in order:
        said = None
        while time.time() < end and not said:
            said = wait_for(serial, f"O1 {kind} {n}", 5) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1) or wait_for(serial, "HELIX-O1-LINUX: done", 0.1) \
                or panicked(serial)
        if not said or not said.startswith("O1 "):
            print(f"[o1] the boot never said \"O1 {kind} {n}\" ({said or 'it did not end either'})")
            return 1
        if kind == "shot":
            still(q, f"{prefix}-{n}.ppm")
        size, wins = where(o1_lines(serial))
        if (kind, n) == ("ready", 1):
            typed(q, "12*34")
            keys(q, ["ret"])
            what = "12*34 and Enter"
        elif (kind, n) == ("shot", 1):
            keys(q, ["ctrl", "c"])
            what = "Ctrl+C"
        elif (kind, n) == ("ready", 2):
            typed(q, "hola")
            time.sleep(PAUSE)
            keys(q, ["ctrl", "s"])
            what = "hola and Ctrl+S"
        elif (kind, n) == ("ready", 3):
            keys(q, ["ctrl", "a"])
            typed(q, "o1.txt")
            time.sleep(PAUSE)
            keys(q, ["ret"])
            what = "Ctrl+A, o1.txt and Enter"
        elif (kind, n) == ("shot", 2):
            calc, editor = wins.get("org.gnome.Calculator"), wins.get("org.gnome.TextEditor")
            if not size or not calc or not editor:
                print(f"[o1] the boot did not say where its screen and the two windows are ({size}, {wins})")
                return 1
            # The calculator's header, where nothing is (its buttons are at its ends), and the
            # middle of the editor's text, which the calculator does not cover.
            header = (calc[0] + 120, calc[1] + 22)
            text = (editor[0] + editor[2] // 2, editor[1] + editor[3] // 2)
            pointer(q, size, *header)
            click(q)
            time.sleep(PAUSE)
            keys(q, ["ctrl", "c"])
            time.sleep(PAUSE)
            pointer(q, size, *text)
            click(q)
            time.sleep(PAUSE)
            keys(q, ["ctrl", "a"])
            keys(q, ["ctrl", "v"])
            time.sleep(PAUSE)
            keys(q, ["ctrl", "s"])
            what = f"a click at {header}, Ctrl+C; a click at {text}, Ctrl+A, Ctrl+V, Ctrl+S"
        elif (kind, n) == ("shot", 3):
            note = places(size)["note"]
            keys(q, ["ctrl", "a"])
            keys(q, ["ctrl", "c"])
            time.sleep(PAUSE)
            pointer(q, size, *note)
            click(q)
            time.sleep(PAUSE)
            keys(q, ["ctrl", "v"])
            what = f"Ctrl+A, Ctrl+C; a click in the note at {note}, Ctrl+V"
        else:
            time.sleep(PAUSE)
            keys(q, END)
            print("[o1] shot 4 taken; Pause")
            continue
        time.sleep(PAUSE)
        keys(q, DONE)
        print(f"[o1] {kind} {n}{' taken' if kind == 'shot' else ''}; sent {what}, Scroll Lock")
    return 0


def bar_band(lines):
    """Where gnome-text-editor's saving bar is: the few pixels under its header, across its window
    (x0, y0, x1, y1), from its line "window org.gnome.TextEditor at X,Y, WxH". It shows while the
    editor saves, and when it shows and goes depends on timing under emulation, on both systems
    (ampliacion.md, O1's note of its third and fourth passes)."""
    _, wins = where(lines)
    e = wins.get("org.gnome.TextEditor")
    return (e[0], e[1] + BAR[0], e[0] + e[2], e[1] + BAR[1]) if e else None


def differing(a_path, b_path, band):
    """How many pixels two screenshots have different outside `band`, and inside it."""
    wa, ha, a = ppm(a_path)
    wb, hb, b = ppm(b_path)
    if (wa, ha) != (wb, hb):
        return wa * ha, 0
    x0, y0, x1, y1 = band
    out = ins = 0
    for i in range(0, len(a), 3):
        if a[i:i + 3] != b[i:i + 3]:
            x, y = (i // 3) % wa, (i // 3) // wa
            if x0 <= x < x1 and y0 <= y < y1:
                ins += 1
            else:
                out += 1
    return out, ins


def compare(helix_log, linux_log, helix_prefix, linux_prefix):
    a, b = o1_lines(helix_log), o1_lines(linux_log)
    same_lines = a == b and len(a) > 0
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    print(f"[o1] the {len(a)} lines \"O1 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same_lines else 'NO'}")
    if not same_lines:
        print(f"[o1]   first difference, line {first + 1}: Hélix {a[first] if first < len(a) else '(none)'!r}, "
              f"Linux {b[first] if first < len(b) else '(none)'!r}")
    strict, shots, inside = [], [], []
    band = bar_band(a)
    for n in (1, 2, 3, 4):
        h, l = f"{helix_prefix}-{n}.ppm", f"{linux_prefix}-{n}.ppm"
        there = os.path.exists(h) and os.path.exists(l)
        strict.append(there and open(h, "rb").read() == open(l, "rb").read())
        # The calculator's (the first) byte for byte; the editor's, but for its saving bar.
        out, ins = differing(h, l, band) if there and not strict[-1] and n > 1 and band else (None, 0)
        shots.append(strict[-1] or out == 0)
        inside.append(ins)
    print(f"[o1] the four screenshots, the same byte for byte: {['yes' if s else 'NO' for s in strict]}")
    if shots != strict:
        print(f"[o1]   and but for the editor's saving bar ({band}, under its header): "
              f"{['yes' if s else 'NO' for s in shots]}; pixels different in the bar: {inside}")

    def both(text):
        return any(text in line for line in a) and any(text in line for line in b)

    o11 = shots[0] and both("O1 launch org.gnome.Calculator: {\"ok\": true") and both("O1 the calculator copied: selection 408")
    print(f"[o1] O1.1, the calculator: 12*34 and Enter, it shows 408 (its copy says so) and the screenshot is the same: "
          f"{'yes' if o11 else 'NO'}")
    o12 = shots[1] and both("O1 ~/o1.txt: helix ") and both("it says \"hola\"")
    print(f"[o1] O1.2, the editor saves ~/o1.txt, the person's, and it says hola: {'yes' if o12 else 'NO'}")
    o13 = shots[2] and shots[3] and both("it says \"408\"") and both("O1 note: 408")
    print(f"[o1] O1.3, the clipboard: the calculator's 408 in the editor, saved, and in the quick note: {'yes' if o13 else 'NO'}")
    o14 = (both("O1 bus folder: helix 700 directory") and both("O1 bus socket: helix 700 socket")
           and both("O1 on the bus: gnome-calculator, user 1000") and both("O1 on the bus: gnome-text-editor, user 1000")
           and both("O1 another account connects to the bus: no, EACCES"))
    print(f"[o1] O1.4, the bus is the person's: in /tmp/run-1000, hers and 0700; ana gets EACCES; both programs on it: "
          f"{'yes' if o14 else 'NO'}")
    return 0 if same_lines and o11 and o12 and o13 and o14 else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 7200)
    if len(sys.argv) == 6 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
