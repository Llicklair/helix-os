#!/usr/bin/env python3
"""ampliacion.md, L1: the person at the greeter and at the desktop, for kernel/l1.sh, with the
standard library only. The boot (tests_l1.rs) says on the serial port what to do next, and this
does it with QEMU's keyboard by QMP, taking a picture after each step:

  wrong     ana (the second one: Right), Enter, a wrong password and Enter
  right     her password and Enter (the field has the focus again)
  desktop   the first boot's assistant: Tab to «Saltar», Enter (its choice goes to her home)
  lock      Super+L; helix's password and Enter (refused); hers and Enter
  logout    Super (the start menu), «cerrar sesion» and Enter, Enter on «Cerrar sesión»
  helix     helix (the first one), Enter, his password and Enter

  l1.py person <qmp socket> <serial log> <folder> [seconds]
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, press  # noqa: E402
from k1 import type_text  # noqa: E402


def person(qmp, serial, folder, seconds=3600):
    p = Person(qmp, serial, folder, "l1")

    def wrong():
        press(p.q, "right")
        press(p.q, "ret")
        time.sleep(2)
        type_text(p.q, "mal\n")
        time.sleep(4)
        p.picture("-wrong")

    def right():
        type_text(p.q, "puerta-ana\n")
        p.picture("-right")

    def desktop():
        time.sleep(5)
        p.picture("-desktop")
        press(p.q, "tab")
        press(p.q, "ret")
        time.sleep(5)
        p.picture("-skipped")

    def lock():
        press(p.q, "meta_l", "l")
        time.sleep(8)
        p.picture("-locked")
        type_text(p.q, "puerta-helix\n")
        time.sleep(8)
        p.picture("-refused")
        type_text(p.q, "puerta-ana\n")
        time.sleep(8)
        p.picture("-unlocked")

    def logout():
        press(p.q, "meta_l")
        time.sleep(4)
        type_text(p.q, "cerrar sesion\n")
        time.sleep(4)
        p.picture("-asked")
        press(p.q, "ret")

    def helix():
        time.sleep(5)
        p.picture("-greeter-again")
        press(p.q, "ret")
        time.sleep(2)
        type_text(p.q, "puerta-helix\n")

    actions = {"wrong": wrong, "right": right, "desktop": desktop, "lock": lock, "logout": logout, "helix": helix}
    return 0 if p.steps("HELIX-L1", actions, seconds) else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "person":
        sys.exit(person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
