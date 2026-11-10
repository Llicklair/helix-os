#!/usr/bin/env python3
"""ampliacion.md, D7: the host's side of kernel/d7.sh, with the standard library only.

  d7.py inject <qmp socket> <serial log> [seconds]
      Waits for "D7 ready" on the serial log, then sends through QEMU's QMP the same keys to
      every system, which go to q35's PS/2 keyboard, its only one: h, o, l, a; Shift with a;
      Ctrl with x; 1, 2, 3; Enter; the four arrows; Home and End; and last F12, which tells the
      program the keys are over. Keys are held 50 ms: Linux repeats a key held 250.
  d7.py cpio <root folder> <init> <out.cpio>
      The initramfs of kernel/d7.sh's Linux (d5.py's, with no modules: Ubuntu's i8042 and atkbd
      are in its kernel).
  d7.py compare <hélix serial> <linux serial>
      Every line starting with "D7 " the same on both, in the same order. Exits with 0 only if
      they are.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import d5  # noqa: E402
from n12 import Qmp, wait_for  # noqa: E402

KEYS = [["h"], ["o"], ["l"], ["a"], ["shift", "a"], ["ctrl", "x"], ["1"], ["2"], ["3"], ["ret"], ["up"], ["down"],
        ["left"], ["right"], ["home"], ["end"]]


def inject(qmp, serial, seconds=1800):
    if not wait_for(serial, "D7 ready", seconds):
        print("[d7] the program never said it was ready")
        return 1
    q = Qmp(qmp)
    for k in KEYS:
        d5.keys(q, k)
    d5.keys(q, ["f12"])
    print(f"[d7] keys sent: {KEYS}; F12")
    return 0


def lines(path):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("latin-1")
        if line.startswith("D7 "):
            out.append(line)
    return out


def compare(helix_log, linux_log):
    a, b = lines(helix_log), lines(linux_log)
    same = a == b and len(a) > 0
    print(f"[d7] the {len(a)} lines \"D7 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same else 'NO'}")
    if not same:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print(f"[d7]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
        for line in a[max(0, i - 3):i + 6]:
            print(f"[d7]   Hélix: {line}")
        for line in b[max(0, i - 3):i + 6]:
            print(f"[d7]   Linux: {line}")
    return 0 if same else 1


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "inject":
        return inject(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800)
    if len(sys.argv) == 5 and sys.argv[1] == "cpio":
        return d5.cpio(*sys.argv[2:])
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
