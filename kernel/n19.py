#!/usr/bin/env python3
"""docs/nucleo.md, N19: updating without fear, for kernel/n19.sh, by QMP, with the standard library
only. The disk is an installed one (helix-install --image, version 1 in slot A, nuria its person);
each boot is a step of the test, and what the host checks between them is n19.sh's.

  n19.py first <qmp> <serial> <folder> [seconds]
      version 1: nuria enters, her first boot learns (N14.3), she writes a note, and in the Terminal
      runs helix-update with disk 1 (version 2), approving it at her console (Ctrl+Alt+H, A).
      Then «Apagar».
  n19.py second <qmp> <serial> <folder> [seconds]
      version 2, on trial in slot B: it does not learn again, comes up well and is marked good
      (N19.3, N19.4). Then N19.6: helix-update with disk 1 (version 1: not newer), disk 2 (version 3
      with a byte of its kernel changed) and disk 3 (version 3, rejected at the console). What
      «Acerca de este equipo» is told is kept in her home. Then «Apagar».
  n19.py third <qmp> <serial> <folder> [seconds]
      version 2 again, now without counting (N19.4); helix-update with disk 1 (version 3, whose
      screen is broken), approved. Then «Apagar».
  n19.py back <qmp> <serial> <folder> [seconds]
      QEMU restarts the machine itself: version 3 tried three times, then back on version 2 by
      itself (N19.5), which says so; nuria enters, and «Acerca de este equipo» is kept. Then «Apagar».
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, kind, press  # noqa: E402
from k1 import type_text  # noqa: E402
from n14 import greeter, power_off, serial_text, skip_assistant, typed_in_terminal, wait_for, write_note  # noqa: E402

USER, PASSWORD = "nuria", "puerta-nuria"
ABOUT = "/usr/bin/python3.12 /usr/share/helix/ui/test/session_check.py --key-file /tmp/run-$(id -u)/key.json system"


def enter(p, seconds=1800):
    """The login screen, and nuria with her password: whether her desktop came."""
    there = greeter(p, seconds)
    p.check("the login screen", there)
    if not there:
        return False
    press(p.q, "ret")
    time.sleep(2)
    type_text(p.q, PASSWORD + "\n")
    time.sleep(60)
    shot = p.picture("-entered")
    inside = kind(shot) != "greeter"
    p.check(f"{USER} enters with her password", inside)
    return inside


def terminal(p):
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "terminal\n")
    time.sleep(30)


def decide(p, n, approve=True, seconds=900):
    """The `n`th proposal to update of this boot, decided at her console: A, or R to reject it."""
    pending = re.compile(r"HELIX-PERSON: proposal (\d+) \(update (\d+)\) by [^ ]+ \(process \d+\), pending")
    end = time.time() + seconds
    found = []
    while time.time() < end and len(found) < n:
        found = pending.findall(serial_text(p))
        if len(found) < n:
            time.sleep(3)
    if len(found) < n:
        p.check(f"proposal {n} to update comes", False)
        return False
    time.sleep(3)
    press(p.q, "ctrl", "alt", "h")
    time.sleep(4)
    p.picture(f"-console-{n}")
    press(p.q, "a" if approve else "r")
    time.sleep(3)
    press(p.q, "esc")
    time.sleep(2)
    return True


def first(p, seconds):
    if not enter(p):
        return
    # Her first session opens with the welcome assistant over the desktop: skipped, or the note's
    # click goes nowhere (the first development boot, 2026-12-11: N19.3 failed so).
    p.check("her first session's welcome assistant comes and is skipped", skip_assistant(p, 180) is True)
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.check("version 1's first boot learns, and keeps what it learned (N14.3)",
            kept and "is kept in /home/.helix/immune" in serial_text(p))
    write_note(p, "antes-de-actualizar")
    terminal(p)
    typed_in_terminal(p, "helix-update 1 > $HOME/n19-update-2.txt 2>&1\n")
    if decide(p, 1):
        written = wait_for(p, "HELIX-KERNEL: slots: version 2 written into slot B", seconds)
        p.check("N19.2: once approved, helix-update writes version 2 into slot B", written)
    time.sleep(10)
    power_off(p, "she powers the machine off from the start menu")


def second(p, seconds):
    trial = wait_for(p, "HELIX-KERNEL: slots: booted from slot B (version 2); the good one is A", 900)
    p.check("N19.2: the next boot is of slot B, version 2, on trial", trial)
    text = serial_text(p)
    p.check("N19.3: version 2 does not learn again: it watches with what version 1 learned",
            "watching with what this machine learned" in text and "the first boot: learning" not in text)
    if not enter(p):
        return
    good = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot B) came up well: it is the good one", seconds)
    p.check("N19.4: version 2 comes up well, and is the good one", good)
    terminal(p)
    typed_in_terminal(p, f"{ABOUT} > $HOME/n19-about-2.json\n")
    # N19.6: not newer; a byte changed; rejected. Each runs once the one before has ended.
    typed_in_terminal(p, "helix-update 1 > $HOME/n19-old.txt 2>&1; helix-update 2 > $HOME/n19-changed.txt 2>&1; "
                         "helix-update 3 > $HOME/n19-rejected.txt 2>&1\n")
    for n, approve in ((1, True), (2, True), (3, False)):
        decide(p, n, approve)
    rejected = wait_for(p, "(update 3) rejected by", 300)
    p.check("N19.6: the third, rejected at her console", rejected)
    time.sleep(20)
    power_off(p, "she powers the machine off from the start menu")


def third(p, seconds):
    good = wait_for(p, "HELIX-KERNEL: slots: booted from slot B (version 2); the good one is B", 900)
    p.check("N19.4: the next boot is of version 2 again, without counting", good)
    if not enter(p):
        return
    terminal(p)
    typed_in_terminal(p, "helix-update 1 > $HOME/n19-update-3.txt 2>&1\n")
    if decide(p, 1):
        written = wait_for(p, "HELIX-KERNEL: slots: version 3 written into slot A", seconds)
        p.check("helix-update writes version 3 (its screen broken) into slot A", written)
    time.sleep(10)
    power_off(p, "she powers the machine off from the start menu")


def back(p, seconds):
    # N21: the kernel says it with the loader's words for what it did (slots-protocol.rs, last_said).
    went = wait_for(p, "HELIX-KERNEL: slots: version 3 (slot A) did not come up well: it used up its tries: "
                       "on version 2 (slot B) by itself", seconds)
    text = serial_text(p)
    tries = text.count("helix-boot: slots: booting slot A (version 3), on trial")
    restarts = text.count("HELIX-KERNEL: slots: slot A did not come up well")
    p.check("N19.5: version 3 is tried three times, and the machine restarts itself after each",
            tries == 3 and restarts == 3, f"({tries} tries, {restarts} restarts)")
    p.check("N19.5: then back on version 2 by itself, and it says so", went and
            "used up its 3 tries: back to slot B by itself" in text)
    if not enter(p):
        return
    terminal(p)
    typed_in_terminal(p, f"{ABOUT} > $HOME/n19-about-5.json\n")
    time.sleep(5)
    power_off(p, "she powers the machine off from the start menu")


def main(what, qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, f"n19-{what}")
    p.off = False
    {"first": first, "second": second, "third": third, "back": back}[what](p, seconds)
    if not p.off:
        p.q.call("quit")
    print(f"[n19] {what}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) < 5:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
