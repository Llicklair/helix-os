#!/usr/bin/env python3
"""Mejora 14 (docs/nucleo.md), P4 in QEMU: the host's side of kernel/m14.sh's boot from the stick.

  m14.py type <qmp socket> <serial log> <phrase>
      Waits for the kernel to ask for the phrase on the screen ("M14.4 on the keyboard, type:"),
      then types it, letter by letter, and Enter, as a person would on the PC. QEMU gives the
      keys to the keyboard the guest has set up, the USB one (as d5.py: input-send-event's
      `device` names a display, not a keyboard). Keys are held 50 ms.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp, wait_for  # noqa: E402

ASKED = "HELIX-KERNEL: M14.4 on the keyboard, type:"


def press(q, name):
    for down in (True, False):
        event = {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}
        q.call("input-send-event", events=[event])
        time.sleep(0.05)
    time.sleep(0.1)


def main():
    if len(sys.argv) != 5 or sys.argv[1] != "type":
        raise SystemExit(__doc__)
    qmp, serial, phrase = sys.argv[2:]
    if not wait_for(serial, ASKED, 7200):
        print("[m14] the kernel never asked for the phrase")
        return 1
    q = Qmp(qmp)
    for c in phrase:
        press(q, "spc" if c == " " else c)
    press(q, "ret")
    print(f"[m14] typed on the keyboard: {phrase!r}, then Enter")
    return 0


if __name__ == "__main__":
    sys.exit(main())
