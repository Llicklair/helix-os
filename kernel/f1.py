#!/usr/bin/env python3
"""ampliacion.md, F1 and T1: the person for kernel/f1.sh (F1.2, F1.3 and T1.3 on Hélix), with the
standard library only. The boot (tests_f1.rs) says on the serial port what to do next, and this
does it with QEMU's keyboard by QMP:

  enter     ana (the second one: Right), Enter, her password and Enter; then, at her desktop,
            Shift every 30 s until the boot is done: unused, the desktop locks itself at 5
            minutes (L1's note), and locked, serve.py answers nothing

  f1.py person <qmp socket> <serial log> <folder> [seconds]
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, press, text  # noqa: E402
from k1 import type_text  # noqa: E402


def person(qmp, serial, folder, seconds=3600):
    p = Person(qmp, serial, folder, "f1")
    end = time.time() + seconds

    def enter():
        press(p.q, "right")
        press(p.q, "ret")
        time.sleep(2)
        type_text(p.q, "puerta-ana\n")
        time.sleep(5)
        p.picture("-entered")
        used = 0
        while time.time() < end:
            t = text(serial)
            if "HELIX-F1: done" in t or "HELIX-KERNEL: PASS" in t or "HELIX-KERNEL: FAIL" in t:
                break
            press(p.q, "shift")
            used += 1
            time.sleep(30)
        # No picture here: once the boot said its verdict, QEMU ends, and with it its QMP (the
        # first run said "the person could not do their part" for that alone).
        print(f"[f1] at her desktop: Shift {used} times", flush=True)

    return 0 if p.steps("HELIX-F1", {"enter": enter}, seconds) else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        sys.exit(person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
