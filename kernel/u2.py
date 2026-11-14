#!/usr/bin/env python3
"""ampliacion.md, U2: the person at the person's console and at the greeter, for kernel/u2.sh,
with the standard library only. The boot (tests_u2.rs) says on the serial port what to do next:

  reject        Ctrl+Alt+H, R (the proposal `account eva`), Esc
  approve luis  Ctrl+Alt+H, A (the proposal `account luis`), its password, Enter, the same again,
                Enter, Esc
  luis enters   at the greeter, the third one (Right, Right), Enter, his password, Enter

  u2.py person <qmp socket> <serial log> <folder> [seconds]
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, press  # noqa: E402
from k1 import type_text  # noqa: E402


def person(qmp, serial, folder, seconds=3600):
    p = Person(qmp, serial, folder, "u2")

    def reject():
        press(p.q, "ctrl", "alt", "h")
        time.sleep(2)
        p.picture("-console")
        press(p.q, "r")
        press(p.q, "esc")

    def approve():
        press(p.q, "ctrl", "alt", "h")
        time.sleep(2)
        press(p.q, "a")
        time.sleep(1)
        p.picture("-asks")
        type_text(p.q, "puerta-luis\n")
        time.sleep(1)
        type_text(p.q, "puerta-luis\n")
        time.sleep(2)
        p.picture("-approved")
        press(p.q, "esc")

    def luis():
        time.sleep(6)
        press(p.q, "right")
        press(p.q, "right")
        press(p.q, "ret")
        time.sleep(2)
        type_text(p.q, "puerta-luis\n")

    actions = {"reject": reject, "approve luis": approve, "luis enters": luis}
    return 0 if p.steps("HELIX-U2", actions, seconds) else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        sys.exit(person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
