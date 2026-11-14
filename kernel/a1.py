#!/usr/bin/env python3
"""ampliacion.md, A1: the person, for kernel/a1.sh, with the standard library only.

  a1.py person <qmp socket> <serial log> [seconds]
      Plays the person by QEMU's QMP: each time the boot says "HELIX-A1: approve N", Ctrl+Alt+H
      (the console opens on the oldest proposal pending), A (approved) and Esc; until the boot
      says "HELIX-A1: done". Exits with 0 if it got there.
  a1.py sha <file>
      The SHA-256 of the file with "x" and a new line more at its end, as the boot makes /tmp/lc.
"""
import hashlib
import os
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


def person(qmp, serial, seconds=1800):
    q = None
    done = 0
    start = time.time()
    while time.time() - start < seconds:
        text = said(serial)
        if "HELIX-A1: done" in text:
            print(f"[a1] the person approved {done} proposal(s)")
            return 0
        if f"HELIX-A1: approve {done + 1}" in text:
            q = q or Qmp(qmp)
            time.sleep(1)
            press(q, "ctrl", "alt", "h")
            for key in ("a", "esc"):
                press(q, key)
            done += 1
            continue
        time.sleep(1)
    print("[a1] the boot never said it was done")
    return 1


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "person":
        return person(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800)
    if len(sys.argv) == 3 and sys.argv[1] == "sha":
        print(hashlib.sha256(open(sys.argv[2], "rb").read() + b"x\n").hexdigest())
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
