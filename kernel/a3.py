#!/usr/bin/env python3
"""ampliacion.md, A3: the person, for kernel/a3.sh, with the standard library only.

  a3.py person <qmp socket> <serial log> [seconds]
      Plays the person by QEMU's QMP: each time the boot says "HELIX-A3: person N approve" (or
      "reject"), Ctrl+Alt+H (the console opens on the oldest proposal pending, which is N), A (or
      R) and Esc; until the boot says "HELIX-A3: done". Exits with 0 if it got there.
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp  # noqa: E402
from p1 import press  # noqa: E402


def said(serial):
    try:
        return open(serial, "rb").read().decode("latin-1")
    except OSError:
        return ""


def person(qmp, serial, seconds=3600):
    q = None
    done = set()
    start = time.time()
    while time.time() - start < seconds:
        text = said(serial)
        asked = [(int(n), how) for n, how in re.findall(r"HELIX-A3: person (\d+) (approve|reject)", text)]
        for n, how in asked:
            if n in done:
                continue
            q = q or Qmp(qmp)
            time.sleep(1)
            press(q, "ctrl", "alt", "h")
            press(q, "a" if how == "approve" else "r")
            press(q, "esc")
            done.add(n)
            print(f"[a3] the person: proposal {n}, {'approved' if how == 'approve' else 'rejected'}")
        if "HELIX-A3: done" in text:
            print(f"[a3] the person decided on {len(done)} proposal(s)")
            return 0
        time.sleep(1)
    print("[a3] the boot never said it was done")
    return 1


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "person":
        return person(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 3600)
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
