#!/usr/bin/env python3
"""docs/nucleo.md, N14.7: «Instalar Hélix» from the person's session, and the disk it installs
booting alone, for kernel/n147.sh, by QMP, with the standard library only.

  n147.py install <qmp socket> <serial log> <folder> <target disk> [seconds]
      the image's first boot (out/helix.img, and a second disk, empty): marta makes her account at
      the greeter (N14.2), opens «Instalar Hélix», gives it the empty disk and nuria's name and
      password, and approves it at her console (Ctrl+Alt+H, A: P1). The installation has ended when
      the target has a GPT (install.rs writes the table last). Then «Apagar» from the start menu.
  n147.py booted <qmp socket> <serial log> <folder> [seconds]
      the installed disk alone, with no helix.img: the login screen is there, nuria —the person the
      installer was given— enters with her password, and this first boot learns and keeps what it
      learned, as N14.3.
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, different, kind, press  # noqa: E402
from k1 import type_text  # noqa: E402
from n14 import first_person, greeter, power_off, serial_text, wait_for  # noqa: E402

# The person the installer is given: nobody on the running image is called this, and the installed
# disk's login screen has only her.
FULL, USER, PASSWORD = "Nuria Vega", "nuria", "puerta-nuria"


def gpt_there(target):
    """Whether the target has a GPT header at sector 1. install.rs writes the table last, after
    reading the system's partition back, so this is the installation's end seen from outside."""
    try:
        with open(target, "rb") as f:
            f.seek(512)
            return f.read(8) == b"EFI PART"
    except OSError:
        return False


def ask_to_install(p):
    """«Instalar Hélix» from the start menu, and its form: the disk is already the empty one (the
    page chooses the first free disk with nothing on it), the focus is on «Tu nombre», and the user
    name follows from it. Then the password twice, and «Instalar».

    That the window really opened is checked here and not left to what follows: on 2026-12-07 the
    start menu's Enter went to the agent, the app never opened, and the typing went nowhere."""
    before = p.picture("-desktop")
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "instalar\n")
    time.sleep(30)
    after = p.picture("-installer")
    changed = different(before, after)
    p.check("N14.7: «Instalar Hélix» opens from the start menu", changed > 0.1,
            f"({changed * 100:.0f} % of the screen is not what it was)")
    type_text(p.q, FULL)
    time.sleep(2)
    press(p.q, "tab")  # the user name the page guessed, nuria: left as it is
    press(p.q, "tab")
    type_text(p.q, PASSWORD)
    press(p.q, "tab")
    type_text(p.q, PASSWORD)
    time.sleep(2)
    p.picture("-form")
    press(p.q, "tab")  # «Instalar»
    press(p.q, "ret")
    time.sleep(10)
    p.picture("-asked-for")


def approve(p, seconds):
    """P1: the kernel says the proposal is pending, and the person approves it at her console
    (Ctrl+Alt+H, then A; Esc closes it). The disk is empty, so one A is enough."""
    pending = re.compile(r"HELIX-PERSON: proposal (\d+) \(install (\d+)\)")
    end = time.time() + seconds
    found = None
    while time.time() < end and not found:
        found = pending.search(serial_text(p))
        if not found:
            time.sleep(2)
    p.check("N14.7: the installer asks the person, by a proposal", bool(found),
            f"(proposal {found.group(1)}, install {found.group(2)})" if found else "")
    if not found:
        return False
    time.sleep(2)
    press(p.q, "ctrl", "alt", "h")
    time.sleep(4)
    p.picture("-console")
    press(p.q, "a")
    time.sleep(3)
    p.picture("-approved")
    press(p.q, "esc")
    allowed = wait_for(p, "may write disk", 120) and "as the person approved" in serial_text(p)
    p.check("N14.7: once she approves it, the kernel lets the installer write the disk", allowed)
    return allowed


def install(p, target, seconds):
    end = time.time() + seconds
    p.check("the login screen", greeter(p, 1800))
    first_person(p)
    # The first boot's assistant: Tab to «Saltar», Enter.
    press(p.q, "tab")
    press(p.q, "ret")
    time.sleep(5)
    ask_to_install(p)
    if not approve(p, 600):
        return
    began = time.time()
    told = 0.0
    while time.time() < end and not gpt_there(target):
        if time.time() - told > 120:
            told = time.time()
            print(f"[n147] installing: {round(time.time() - began)} s so far, waiting for the target's table",
                  flush=True)
        time.sleep(10)
    done = gpt_there(target)
    p.check("N14.7: «Instalar Hélix» installs on the empty disk", done)
    time.sleep(10)
    p.picture("-installed")
    for line in serial_text(p).splitlines():
        if "HELIX-PERSON: proposal" in line or "HELIX-KERNEL: I1:" in line:
            print(f"[n147] {line.strip()}", flush=True)
    power_off(p, "N14.7: she powers the machine off from the start menu")


def booted(p, seconds):
    """The installed disk alone: nobody made an account here at a greeter, the installer did, so
    the login screen comes up with nuria (no first boot's assistant). Her password is the proof
    that she is the person the installer was given."""
    learning = wait_for(p, "HELIX-IMMUNE: the first boot: learning", 900)
    p.check("N14.7: the installed disk's first boot learns, as N14.3", learning)
    there = greeter(p, 1800)
    p.check("N14.7: the installed disk alone comes up at the login screen", there)
    if not there:
        return
    p.picture("-greeter")
    press(p.q, "ret")
    time.sleep(2)
    type_text(p.q, PASSWORD + "\n")
    time.sleep(60)
    shot = p.picture("-entered")
    p.check(f"N14.7: {USER}, the person the installer was given, enters with her password",
            kind(shot) != "greeter")
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.picture("-learned")
    p.check("N14.7: what her first boot learned is kept",
            kept and "is kept in /home/.helix/immune" in serial_text(p))


def main(what, qmp, serial, folder, target, seconds):
    p = Person(qmp, serial, folder, f"n147-{what}")
    p.off = False
    if what == "install":
        install(p, target, seconds)
    else:
        booted(p, seconds)
    if not p.off:
        p.q.call("quit")
    print(f"[n147] {what}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) >= 6 and sys.argv[1] == "install":
        sys.exit(main("install", sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5],
                      int(sys.argv[6]) if len(sys.argv) > 6 else 5400))
    if len(sys.argv) >= 5 and sys.argv[1] == "booted":
        sys.exit(main("booted", sys.argv[2], sys.argv[3], sys.argv[4], None,
                      int(sys.argv[5]) if len(sys.argv) > 5 else 5400))
    print(__doc__)
    sys.exit(2)
