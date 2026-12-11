#!/usr/bin/env python3
"""ampliacion.md, K1: the person at helix-term, for kernel/k1.sh, with the standard library only.

  k1.py person <qmp socket> <serial log> <folder> [seconds]
      When the boot says "HELIX-K1: ready", types on the terminal by QEMU's QMP and reads the
      screen from QMP's screenshots, letter by letter, with the kernel's own letters (font.txt):
      first it logs in as helix (U1); then the shell's prompt; `echo hola $((6*7))` and what it
      says; `sleep 30` and ^C; `stty size`; `exit` and the login again, and helix again. Last it
      types `touch /tmp/k1.done`, which ends the boot. Exits with 0 only if every check passed;
      the screens it read go to the folder.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, wait_for  # noqa: E402

FONT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "helix-kernel", "src", "font.txt")
CELL_W, CELL_H, SCALE = 12, 18, 2

# QMP's names of the keys, for the letters that need no Shift and those that do.
PLAIN = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", "=": "equal", "\n": "ret", ",": "comma", ";": "semicolon"}
SHIFTED = {"$": "4", "(": "9", ")": "0", "*": "8", ">": "dot", "_": "minus", "!": "1", "+": "equal", ":": "semicolon",
           "&": "7"}


def glyphs():
    """Each letter as its 9 rows of 5 dots, from the top of its cell (the tail ones dropped)."""
    out = {}
    for line in open(FONT, encoding="utf-8").read().split("\n"):
        if line.startswith("//") or len(line) < 2:
            continue
        c, words = line[0], line[2:].split()
        drop = 0
        if words and words[0].startswith("+"):
            drop, words = int(words[0][1:]), words[1:]
        rows = ["....."] * 9
        for i, w in enumerate(words[:7]):
            rows[i + drop] = w
        out[tuple(rows)] = c
    return out


GLYPHS = glyphs()


def ppm(path):
    data = open(path, "rb").read()
    fields, at = [], 0
    while len(fields) < 4:
        while data[at:at + 1].isspace():
            at += 1
        end = at
        while not data[end:end + 1].isspace():
            end += 1
        fields.append(data[at:end])
        at = end
    return int(fields[1]), int(fields[2]), data[at + 1:]


def read_screen(path):
    """The screen's text, a line a row, as helix-term draws it."""
    w, h, px = ppm(path)

    def pixel(x, y):
        i = (y * w + x) * 3
        return px[i:i + 3]

    lines = []
    for row in range(h // CELL_H):
        text = ""
        for col in range(w // CELL_W):
            x0, y0 = col * CELL_W, row * CELL_H
            ground = pixel(x0 + CELL_W - 1, y0 + 1)
            rows = tuple(
                "".join("#" if pixel(x0 + dx * SCALE, y0 + dy * SCALE) != ground else "." for dx in range(5))
                for dy in range(9))
            text += GLYPHS.get(rows, "?")
        lines.append(text.rstrip())
    return lines


def press(q, *names):
    for down in (True, False):
        for name in names if down else reversed(names):
            q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])
            time.sleep(0.05)
    time.sleep(0.05)


def type_text(q, text):
    for c in text:
        if c.isalpha() and c.isupper():
            press(q, "shift", c.lower())
        elif c.isalnum():
            press(q, c)
        elif c in PLAIN:
            press(q, PLAIN[c])
        elif c in SHIFTED:
            press(q, "shift", SHIFTED[c])
        else:
            raise ValueError(f"no key for {c!r}")


class Person:
    def __init__(self, q, folder):
        self.q, self.folder, self.n, self.failed = q, folder, 0, []

    def screen(self):
        self.n += 1
        path = f"{self.folder}/k1-{self.n}.ppm"
        self.q.call("screendump", filename=path)
        time.sleep(0.3)
        return read_screen(path)

    def check(self, what, good, lines):
        shown = [line for line in lines if line]
        print(f"[k1] {what}: {'yes' if good else 'no'}")
        if not good:
            self.failed.append(what)
            for line in shown[-12:]:
                print(f"  | {line}")


def last(lines):
    shown = [line for line in lines if line]
    return shown[-1] if shown else ""


def login(p, q):
    """U1: helix enters at helix-term's login, with the test machine's password."""
    for wanted, typed in (("login:", "helix\n"), ("Password:", "puerta-helix\n")):
        start = time.time()
        while not last(p.screen()).endswith(wanted) and time.time() - start < 30:
            time.sleep(1)
        type_text(q, typed)
    start = time.time()
    while last(p.screen()) != "$" and time.time() - start < 40:
        time.sleep(1)


def person(qmp, serial, folder, seconds=1800):
    if not wait_for(serial, "HELIX-K1: ready", seconds):
        print("[k1] the boot never said it was ready")
        return 1
    q = Qmp(qmp)
    p = Person(q, folder)
    time.sleep(3)
    login(p, q)
    lines = p.screen()
    p.check("the shell's prompt is on the screen", last(lines) == "$", lines)
    type_text(q, "echo hola $((6*7))\n")
    time.sleep(3)
    lines = p.screen()
    p.check("echo hola $((6*7)) and its hola 42", "$ echo hola $((6*7))" in lines and "hola 42" in lines, lines)
    type_text(q, "sleep 30\n")
    time.sleep(2)
    press(q, "ctrl", "c")
    start, back = time.time(), False
    while time.time() - start < 3 and not back:
        lines = p.screen()
        back = last(lines) == "$" and any(line.startswith("$ sleep 30") for line in lines)
    p.check(f"^C stopped sleep 30, the prompt back in {time.time() - start:.1f} s", back, lines)
    type_text(q, "stty size\n")
    time.sleep(3)
    lines = p.screen()
    w, h, _ = ppm(f"{folder}/k1-{p.n}.ppm")
    size = f"{h // CELL_H} {w // CELL_W}"
    p.check(f"stty size says the grid, {size}", size in lines, lines)
    type_text(q, "exit\n")
    time.sleep(5)
    lines = p.screen()
    p.check("after exit, the login again", last(lines).endswith("login:"), lines)
    login(p, q)
    type_text(q, "touch /tmp/k1.done\n")
    print("[k1] the last screen:")
    for line in [line for line in p.screen() if line][-14:]:
        print(f"  | {line}")
    print(f"[k1] {5 - len(p.failed)} of 5 checks of the screen passed")
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        sys.exit(person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 1800))
    print(__doc__)
    sys.exit(2)
