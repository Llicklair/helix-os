#!/usr/bin/env python3
"""ampliacion.md, R1: the person and the cable, for kernel/r1.sh, with the standard library only.

  r1.py drive <qmp socket> <serial log> [seconds]
      Watches the serial log and does what it asks, in order, until it says it is done:
      "HELIX-R1: approve N", Ctrl+Alt+H, A and Esc (the person); "HELIX-R1: unplug" or
      "R1-WAIT unplug", the cable out (QMP set_link of net0); "HELIX-R1: plug" or
      "R1-WAIT plug", in again. Done: "HELIX-R1: done" or "HELIX-R1-LINUX: done".
  r1.py compare <hélix serial> <linux serial>
      Every line starting with "R1 with", "R1 without" or "R1 again" the same on both. Exits with
      0 only if they are.
  r1.py same <serial> <phase> <other phase>
      The lines of one phase the same as those of another (boot 2's and boot 1's, on Hélix).
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp  # noqa: E402
from p1 import press  # noqa: E402


def text(path):
    try:
        return open(path, "rb").read().decode("latin-1")
    except OSError:
        return ""


def drive(qmp, serial, seconds=1800):
    q = None
    seen = {"approve": 0, "unplug": 0, "plug": 0}
    start = time.time()
    while time.time() - start < seconds:
        t = text(serial)
        if "HELIX-R1: done" in t or "HELIX-R1-LINUX: done" in t:
            print(f"[r1] done: approved {seen['approve']}, the cable out {seen['unplug']} and in {seen['plug']} time(s)")
            return 0
        if f"HELIX-R1: approve {seen['approve'] + 1}" in t:
            q = q or Qmp(qmp)
            time.sleep(1)
            press(q, "ctrl", "alt", "h")
            for key in ("a", "esc"):
                press(q, key)
            seen["approve"] += 1
            continue
        for what, up in (("unplug", False), ("plug", True)):
            asked = t.count(f"HELIX-R1: {what}\n") + t.count(f"HELIX-R1: {what}\r") + t.count(f"R1-WAIT {what}\n") + t.count(f"R1-WAIT {what}\r")
            if asked > seen[what]:
                q = q or Qmp(qmp)
                q.call("set_link", name="net0", up=up)
                print(f"[r1] the cable {'in' if up else 'out'}")
                seen[what] += 1
        time.sleep(1)
    print("[r1] the boot never said it was done")
    return 1


def lines(path, prefixes):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("latin-1")
        if any(line.startswith(p + " ") for p in prefixes):
            out.append(line)
    return out


def compare(helix_log, linux_log):
    phases = ["R1 with", "R1 without", "R1 again"]
    a, b = lines(helix_log, phases), lines(linux_log, phases)
    same = a == b and len(a) > 0
    print(f"[r1] the {len(a)} lines \"R1 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same else 'NO'}")
    if not same:
        for x, y in zip(a + [""] * (len(b) - len(a)), b + [""] * (len(a) - len(b))):
            if x != y:
                print(f"[r1]   Hélix: {x}")
                print(f"[r1]   Linux: {y}")
    return 0 if same else 1


def same(path, phase, other):
    a = [line.replace(f"R1 {phase} ", "R1 ", 1) for line in lines(path, [f"R1 {phase}"])]
    b = [line.replace(f"R1 {other} ", "R1 ", 1) for line in lines(path, [f"R1 {other}"])]
    return a, b


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "drive":
        return drive(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800)
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(sys.argv[2], sys.argv[3])
    if len(sys.argv) == 5 and sys.argv[1] == "same":
        a = [line.replace(f"R1 {sys.argv[3]} ", "R1 ", 1) for line in lines(sys.argv[2], [f"R1 {sys.argv[3]}"])]
        b = [line.replace(f"R1 {sys.argv[4]} ", "R1 ", 1) for line in lines(sys.argv[2], [f"R1 {sys.argv[4]}"])]
        print(f"[r1] boot 2's {len(a)} lines and boot 1's {len(b)} with the cable are the same: {'yes' if a == b and a else 'NO'}")
        return 0 if a == b and a else 1
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
