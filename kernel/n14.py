#!/usr/bin/env python3
"""docs/nucleo.md, N14 (development, while N14.3 and N14.4 are built): the person at the greeter
and the desktop, for kernel/n14.sh, by QMP, with the standard library only.

  n14.py 1 <qmp socket> <serial log> <folder> [seconds]
      the first boot: ana enters, skips the assistant, and stays until the kernel says what it
      learned is kept; then QEMU quits
  n14.py 2 <qmp socket> <serial log> <folder> [seconds]
      the next boot: the kernel must say it watches with what was kept, before ana enters; she
      enters, opens Archivos, writes in the quick note, waits, and QEMU quits; every escalation
      after she enters is counted
  n14.py 1i | 2i ...
      the same, of the image a person boots (IMAGE=1, N14.1): in the first, nobody is there, and
      Marta makes her account at the greeter (N14.2); in the second, she is the one to choose
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person, different, kind, press, text  # noqa: E402
from k1 import type_text  # noqa: E402


def wait_for(p, what, seconds):
    end = time.time() + seconds
    while time.time() < end:
        t = text(p.serial).replace("\r", "")
        if any(w in t for w in (what if isinstance(what, tuple) else (what,))):
            return True
        if "PANIC" in t or "panicked" in t:
            return False
        time.sleep(2)
    return False


def serial_text(p):
    """The serial port as UTF-8 (the kernel's arrows, «→»; b1.text reads it as Latin-1)."""
    try:
        return open(p.serial, "rb").read().decode("utf-8", "replace").replace("\r", "")
    except OSError:
        return ""


def greeter(p, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if kind(p.picture()) == "greeter":
            time.sleep(5)
            return True
        time.sleep(5)
    return False


def enter_as_ana(p):
    """L1's way: ana is the second at the greeter."""
    press(p.q, "right")
    press(p.q, "ret")
    time.sleep(2)
    type_text(p.q, "puerta-ana\n")
    time.sleep(60)
    p.picture("-entered")


def enter_as_marta(p):
    """The only one at the greeter: Enter on her, her password."""
    press(p.q, "ret")
    time.sleep(2)
    type_text(p.q, "puerta-marta\n")
    time.sleep(60)
    p.picture("-entered")


def first_person(p):
    """N14.2: nobody yet; the greeter's form has the focus on «Tu nombre». The account's name comes
    from it (marta), then the password twice, and Enter."""
    p.picture("-nobody")
    type_text(p.q, "Marta Ruiz")
    press(p.q, "tab")
    press(p.q, "tab")
    type_text(p.q, "puerta-marta")
    press(p.q, "tab")
    type_text(p.q, "puerta-marta\n")
    made = wait_for(p, "HELIX-KERNEL: accounts: the first person, marta, made at the first boot", 300)
    p.check("N14.2 the first person is made at the greeter", made)
    time.sleep(60)
    p.picture("-entered")


def write_note(p, word="hola-n14"):
    """N14.8: a word in the quick note (N13's way: the tablet on it, a click, the keys)."""
    w, h = 1280, 800
    at = (w - 160, 420)
    p.q.events("tab0", [{"type": "abs", "data": {"axis": "x", "value": -(-at[0] * 32768 // w)}},
                        {"type": "abs", "data": {"axis": "y", "value": -(-at[1] * 32768 // h)}}])
    time.sleep(1)
    for down in (True, False):
        p.q.events("tab0", [{"type": "btn", "data": {"down": down, "button": "left"}}])
        time.sleep(0.1)
    time.sleep(4)
    type_text(p.q, word)
    time.sleep(15)
    p.picture("-note")


def power_off(p, what="N14.8 (development): the machine powers off from the start menu"):
    """«Apagar» from the start menu, confirmed with Enter; the machine must go by itself.

    The machine may go on the first Enter or wait for the confirmation, so QMP dying while it is
    asked is the machine having gone already, not a failure: what is checked below is that it went
    (on 2026-12-07 the pipe broke on the confirming Enter, with the machine already powering off).
    """
    try:
        press(p.q, "meta_l")
        time.sleep(4)
        type_text(p.q, "apagar\n")
        time.sleep(4)
        p.picture("-asked")
        press(p.q, "ret")
    except OSError as e:
        print(f"[{p.name}] the machine went while it was being asked: {e}", flush=True)
    end = time.time() + 300
    while time.time() < end:
        try:
            p.q.call("query-status")
        except Exception:
            p.check(what, True)
            p.off = True
            return
        time.sleep(3)
    p.check(what, False)


def write_note_and_power_off(p):
    write_note(p)
    power_off(p)


def first(p, seconds, image=False):
    p.check("the first boot learns", wait_for(p, "HELIX-IMMUNE: the first boot: learning", 600))
    p.check("the greeter", greeter(p, 1800))
    (first_person if image else enter_as_ana)(p)
    # The first boot's assistant: Tab to «Saltar», Enter.
    press(p.q, "tab")
    press(p.q, "ret")
    time.sleep(5)
    p.picture("-skipped")
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.picture("-learned")
    p.check("what was learned is kept", kept and "is kept in /home/.helix/immune" in text(p.serial))
    write_note_and_power_off(p)


def second(p, seconds, image=False):
    t0 = time.time()
    p.check("the next boot watches with what was kept",
            wait_for(p, "HELIX-IMMUNE: Linux: watching with what this machine learned", 600))
    p.check("the greeter", greeter(p, 1800))
    before = len(re.findall(r"HELIX-KERNEL: immune:", serial_text(p)))
    (enter_as_marta if image else enter_as_ana)(p)
    press(p.q, "tab")
    press(p.q, "ret")
    time.sleep(10)
    # E2 of N13: Archivos, then «hola» in the quick note. That the window opened is checked, and
    # not taken for granted: until 2026-12-07 the start menu's Enter went to the agent, Archivos
    # never opened, and this step passed all the same because only the escalations were counted.
    before = p.picture("-desktop")
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "archivos\n")
    time.sleep(20)
    p.picture("-archivos")
    press(p.q, "esc")
    time.sleep(5)
    changed = different(before, p.picture("-with-archivos"))
    p.check("E2 of N13: Archivos opens from the start menu", changed > 0.1,
            f"({changed * 100:.0f} % of the screen is not what it was)")
    time.sleep(max(0, min(180, seconds - (time.time() - t0) - 60)))
    p.picture("-after")
    said = [line for line in serial_text(p).splitlines() if "HELIX-KERNEL: immune:" in line]
    after = said[before:]
    # A registration the person's approval kept from being a measure ("immune: not done", P1 and
    # R3) says the level the engine asked for: it is not a measure, and does not count as one.
    above_log = [line for line in after
                 if "immune: not done" not in line and re.search(r"→ (watch|limit|isolate)", line)]
    for line in after:
        print(f"[n14] {line.strip()}", flush=True)
    p.check("N14.4 (development): nobody above log while the person uses the desktop", not above_log,
            f"({len(after)} escalations, {len(above_log)} above log)")
    # N14.5 (development): an intruder from the Terminal, in the background so that its shell
    # stays free when the intruder is frozen.
    marks = len(serial_text(p).splitlines())
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "terminal\n")
    time.sleep(30)
    type_text(p.q, "linux-check intruso shell &\n")
    time.sleep(60)
    type_text(p.q, "linux-check intruso shadow &\n")
    time.sleep(30)
    p.picture("-intruder")
    new = serial_text(p).splitlines()[marks:]
    blocked = [line for line in new if "law: `linux-check` reading /etc/shadow BLOCKED" in line]
    shell = [line for line in new if "HELIX-KERNEL: immune:" in line and "linux-check" in line
             and "immune: not done" not in line and re.search(r"→ (watch|limit|isolate)", line)]
    for line in blocked + shell:
        print(f"[n14] {line.strip()}", flush=True)
    p.check("N14.5 (development): the law blocks reading /etc/shadow", bool(blocked))
    p.check("N14.5 (development): the engine escalates the reverse shell", bool(shell))
    # The desktop still answers: the start menu opens and closes.
    press(p.q, "meta_l")
    time.sleep(6)
    p.picture("-still")
    press(p.q, "esc")


def main(boot, qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, f"n14-{boot}")
    p.off = False
    (first if boot.startswith("1") else second)(p, seconds, image=boot.endswith("i"))
    if not p.off:
        p.q.call("quit")
    print(f"[n14] boot {boot}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] in ("1", "2", "1i", "2i"):
        sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
