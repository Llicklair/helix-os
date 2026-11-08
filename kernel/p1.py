#!/usr/bin/env python3
"""ampliacion.md, P1: the person, for kernel/p1.sh, with the standard library only.

  p1.py person <qmp socket> <serial log> <folder> [seconds]
      Plays the person by QEMU's QMP. When the boot says "HELIX-P1: ready": a screenshot, then
      Ctrl+Alt+H (the console opens), a screenshot, A, A, R and Esc, and a screenshot. When it
      says "HELIX-P1: again": Ctrl+Alt+H, A and Esc. The screenshots go to the folder.
  p1.py screen <folder>
      The console was on the screen (the pixels that changed when it opened), and when it closed
      every one of them was back as before. Exits with 0 only if so.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, wait_for  # noqa: E402


def press(q, *names):
    """Keys held down in order, then let go in the other order."""
    for down in (True, False):
        for name in names if down else reversed(names):
            q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])
            time.sleep(0.2)
    time.sleep(0.8)


def person(qmp, serial, folder, seconds=1800):
    if not wait_for(serial, "HELIX-P1: ready", seconds):
        print("[p1] the boot never said it was ready")
        return 1
    q = Qmp(qmp)
    time.sleep(1)
    q.call("screendump", filename=f"{folder}/p1-before.ppm")
    press(q, "ctrl", "alt", "h")
    time.sleep(1)
    q.call("screendump", filename=f"{folder}/p1-during.ppm")
    for key in ("a", "a", "r", "esc"):
        press(q, key)
    q.call("screendump", filename=f"{folder}/p1-after.ppm")
    if not wait_for(serial, "HELIX-P1: again", seconds):
        print("[p1] the boot never asked again")
        return 1
    press(q, "ctrl", "alt", "h")
    for key in ("a", "esc"):
        press(q, key)
    print("[p1] the person: Ctrl+Alt+H, A, A, R, Esc; then Ctrl+Alt+H, A, Esc")
    return 0


def ppm(path):
    data = open(path, "rb").read()
    fields, at = [], 0
    while len(fields) < 4:
        while data[at : at + 1].isspace():
            at += 1
        if data[at : at + 1] == b"#":
            at = data.index(b"\n", at)
            continue
        end = at
        while not data[end : end + 1].isspace():
            end += 1
        fields.append(data[at:end])
        at = end
    return int(fields[1]), int(fields[2]), data[at + 1 :]


def screen(folder):
    try:
        (w, h, before), (_, _, during), (_, _, after) = (
            ppm(f"{folder}/p1-{name}.ppm") for name in ("before", "during", "after"))
    except (OSError, ValueError, IndexError) as e:
        print(f"[p1] the screenshots: {e}")
        return 1
    changed = [i for i in range(0, len(before), 3) if before[i : i + 3] != during[i : i + 3]]
    back = all(after[i : i + 3] == before[i : i + 3] for i in changed)
    shown = len(changed) > 10_000
    print(f"[p1] the screen ({w}x{h}): the console changed {len(changed)} pixels ({'yes' if shown else 'no'}); "
          f"when it closed, all of them were back as before: {'yes' if back else 'no'}")
    return 0 if shown and back else 1


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        return person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 1800)
    if len(sys.argv) >= 3 and sys.argv[1] == "screen":
        return screen(sys.argv[2])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
