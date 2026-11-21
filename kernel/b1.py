#!/usr/bin/env python3
"""ampliacion.md, B1: the person at the system boot, for kernel/b1.sh, with the standard library
only; and the helpers of kernel/l1.py and kernel/u2.py, which drive the same system.

  b1.py watch <qmp socket> <serial log> <folder> [seconds]
      From the start, a picture of the screen every 2 s by QMP: first the kernel's boot screen
      (Hélix's ground, and the bar where bootscreen.rs draws it), then the greeter (its ground,
      #0b1220, in most of the picture), with nobody touching anything. When the boot says
      "HELIX-B1: ready": a picture; Ctrl+Alt+F2, and helix-term's «login:» read with the kernel's
      letters (as k1.py); Ctrl+Alt+F1, and the greeter as it was (under 0.5 % of the pixels
      different). Last, Ctrl+Alt+F2, helix enters at the terminal and touches /tmp/b1.done.
  b1.py fallback <qmp socket> <serial log> <folder> [seconds]
      The desktop cannot start: when the boot says ready, the terminal is in front and says why
      ("desktop could not start"), with «login:» after it; helix enters and touches /tmp/b1.done.
Exits with 0 only if every check passed; the pictures go to the folder.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from k1 import login, ppm, read_screen, type_text  # noqa: E402
from n12 import Qmp  # noqa: E402

GROUND = (0x04, 0x07, 0x0C)
ACCENT = (0x3D, 0xF5, 0xC4)
GREETER = (0x0B, 0x12, 0x20)
# bootscreen.rs's TRACK: the bar before it fills.
TRACK = (0x1C, 0x25, 0x33)


def press(q, *names):
    """Keys held down in order, then let go in the other order."""
    for down in (True, False):
        for name in names if down else reversed(names):
            q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])
            time.sleep(0.15)
    time.sleep(0.5)


def text(path):
    try:
        return open(path, "rb").read().decode("latin-1")
    except OSError:
        return ""


def share(px, color, tolerance=2):
    """The share of the pixels of a P6 image's data that are `color` (each channel within
    `tolerance`), looking at one pixel in 7."""
    n = hits = 0
    for i in range(0, len(px) - 2, 21):
        n += 1
        hits += all(abs(px[i + k] - color[k]) <= tolerance for k in range(3))
    return hits / max(n, 1)


def kind(path):
    """What a picture shows: "boot" (the kernel's boot screen, with its bar, empty or not),
    "greeter", "ground" (helix-display with nothing on it yet), or "other"."""
    w, h, px = ppm(path)
    if share(px, GREETER) > 0.5:
        return "greeter"
    if share(px, GROUND) > 0.85:
        # bootscreen.rs: the bar a third of the screen wide, at height / 2 + 3 * dot.
        dot = max(h // 90, 2)
        y = h // 2 + 3 * dot + 1
        row = px[(y * w + w // 3) * 3:(y * w + w // 3 + 4) * 3]
        # The bar empty is its track: the disk's self-test comes before the first step, and the
        # final pass of 2026-11-21 saw only that, then helix-display's ground.
        if any(abs(row[k] - ACCENT[k]) <= 2 for k in range(3)) or share(px, ACCENT) > 0.0005 \
                or share(px, TRACK) > 0.0005:
            return "boot"
        return "ground"
    return "other"


def different(a, b):
    """The share of pixels that differ between two P6 pictures of the same size."""
    wa, ha, pa = ppm(a)
    wb, hb, pb = ppm(b)
    if (wa, ha) != (wb, hb):
        return 1.0
    diff = sum(1 for i in range(0, len(pa), 3) if pa[i:i + 3] != pb[i:i + 3])
    return diff / (wa * ha)


class Person:
    """QMP as the person: pictures and keys, and what the serial port asks ("HELIX-<X>: <step>")."""

    def __init__(self, qmp, serial, folder, name):
        self.q, self.serial, self.folder, self.name = Qmp(qmp), serial, folder, name
        self.n, self.failed, self.passed = 0, [], 0

    def picture(self, label=""):
        self.n += 1
        path = os.path.join(self.folder, f"{self.name}-{self.n:03d}{label}.ppm")
        self.q.call("screendump", filename=path)
        time.sleep(0.5)
        return path

    def check(self, what, good, detail=""):
        print(f"[{self.name}] {what}: {'yes' if good else 'NO'} {detail}".rstrip(), flush=True)
        if good:
            self.passed += 1
        else:
            self.failed.append(what)

    def steps(self, prefix, actions, seconds):
        """Does each action when the serial port first says "<prefix>: <step>", until it says
        "<prefix>: done" (or the boot ends). Whether it got there."""
        done, end = set(), time.time() + seconds
        while time.time() < end:
            t = text(self.serial)
            if f"{prefix}: done" in t or "HELIX-KERNEL: PASS" in t or "HELIX-KERNEL: FAIL" in t:
                return True
            for step, act in actions.items():
                if step not in done and f"{prefix}: {step}\n" in t.replace("\r", ""):
                    print(f"[{self.name}] the boot asks: {step}", flush=True)
                    time.sleep(2)
                    act()
                    done.add(step)
            time.sleep(1)
        print(f"[{self.name}] the boot never said it was done")
        return False


class Screen:
    """k1.login wants .screen(): helix-term's lines."""

    def __init__(self, person):
        self.p = person

    def screen(self):
        return read_screen(self.p.picture("-term"))


def watch(qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, "b1")
    seen, end = [], time.time() + seconds
    while time.time() < end and "HELIX-B1: ready" not in text(serial):
        k = kind(p.picture())
        if not seen or seen[-1] != k:
            seen.append(k)
            print(f"[b1] the screen: {k}", flush=True)
        # The boot screen lasts from the kernel's start to helix-display's: look often until it
        # is seen (the second chain of boots missed it at one picture every 2 s).
        time.sleep(0.5 if "boot" not in seen else 2)
    # One more, now that the greeter is said to be there: WebKit paints it a moment after the
    # kiosk says it loaded, so for a minute at most, until it is there.
    for _ in range(30):
        k = kind(p.picture())
        if seen[-1:] != [k]:
            seen.append(k)
            print(f"[b1] the screen: {k}", flush=True)
        if k == "greeter":
            break
        time.sleep(2)
    # What the firmware shows before the kernel is the firmware's, not Hélix's: from the boot
    # screen on.
    kernel = seen[seen.index("boot"):] if "boot" in seen else seen
    order = [s for s in kernel if s != "ground"]
    # Between them, WebKit may show a page half painted for a picture or two: that is the greeter
    # coming, not something else (the third chain of boots saw boot, other, greeter).
    p.check("B1.1 the boot screen first, then the greeter", order[:1] == ["boot"] and order[-1:] == ["greeter"],
            f"(the screens, in order: {seen})")
    time.sleep(5)
    before = p.picture("-greeter")
    press(p.q, "ctrl", "alt", "f2")
    time.sleep(4)
    lines = read_screen(p.picture("-f2"))
    shown = [line for line in lines if line]
    p.check("B1.2 Ctrl+Alt+F2 brings helix-term with its login:", bool(shown) and shown[-1].endswith("login:"),
            f"(its last line: {shown[-1:] })")
    press(p.q, "ctrl", "alt", "f1")
    time.sleep(6)
    after = p.picture("-f1")
    d = different(before, after)
    p.check("B1.2 Ctrl+Alt+F1 gives the greeter back as it was", kind(after) == "greeter" and d < 0.005,
            f"({d * 100:.3f} % of the pixels differ)")
    press(p.q, "ctrl", "alt", "f2")
    time.sleep(3)
    s = Screen(p)
    login(s, p.q)
    type_text(p.q, "touch /tmp/b1.done\n")
    print(f"[b1] {p.passed} of {p.passed + len(p.failed)} checks of the screen passed")
    return 0 if not p.failed else 1


def fallback(qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, "b1-fallback")
    end = time.time() + seconds
    while time.time() < end and "HELIX-B1: ready" not in text(serial):
        time.sleep(2)
    time.sleep(4)
    lines = [line for line in read_screen(p.picture("-term")) if line]
    said = " ".join(lines).lower()
    p.check("B1.3 the terminal says why", "desktop could not start" in said and "pantalla" in said,
            f"(its lines: {lines[-6:]})")
    p.check("B1.3 and asks login:", bool(lines) and lines[-1].endswith("login:"))
    login(Screen(p), p.q)
    type_text(p.q, "touch /tmp/b1.done\n")
    print(f"[b1] {p.passed} of {p.passed + len(p.failed)} checks of the screen passed")
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] in ("watch", "fallback"):
        run = watch if sys.argv[1] == "watch" else fallback
        sys.exit(run(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
