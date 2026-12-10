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
from k1 import ppm, type_text  # noqa: E402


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
    """Whether the login screen comes within `seconds`; when it was first seen goes to
    p.greeter_at (N14.10)."""
    end = time.time() + seconds
    while time.time() < end:
        if kind(p.picture()) == "greeter":
            p.greeter_at = time.time()
            time.sleep(5)
            return True
        time.sleep(5)
    return False


def until_desktop(p, seconds):
    """N14.10: how long until the desktop is drawn and still: no longer the login screen, nor the
    ground or the boot screen, and two pictures 5 s apart almost the same. None if it never was."""
    t0, end, last = time.time(), time.time() + seconds, None
    while time.time() < end:
        shot = p.picture()
        if kind(shot) == "other":
            if last and different(last, shot) < 0.01:
                return time.time() - t0
            last = shot
        else:
            last = None
        time.sleep(5)
    return None


def settled(p, before, least, seconds):
    """A picture every 3 s until one differs from `before` by at least `least` and the next is
    within 1 % of it (what came has finished coming): that picture; or None when `seconds` pass."""
    end, last = time.time() + seconds, None
    while time.time() < end:
        shot = p.picture()
        if different(before, shot) >= least:
            if last and different(last, shot) < 0.01:
                return shot
            last = shot
        else:
            last = None
        time.sleep(3)
    return None


def start_menu(p, desktop):
    """Super, and the start menu seen on the screen before anything is typed into it (under
    emulation it can take seconds, and what is typed before it is there goes nowhere: seen on
    2026-12-10). Once more if it did not come. Whether it came."""
    for _ in range(2):
        press(p.q, "meta_l")
        if settled(p, desktop, 0.02, 30):
            return True
        press(p.q, "esc")
        time.sleep(3)
    return False


# The first boot's assistant, by its «Siguiente»: a teal button at the card's bottom right.
ASSISTANT_BUTTON = (900, 588, 960, 606)
TEAL = (79, 195, 161)


def assistant_on(path):
    """Whether the first boot's assistant is on the screen in this picture."""
    w, _, px = ppm(path)
    x0, y0, x1, y1 = ASSISTANT_BUTTON
    hits = total = 0
    for y in range(y0, y1):
        for x in range(x0, x1, 2):
            i = (y * w + x) * 3
            total += 1
            hits += all(abs(px[i + k] - TEAL[k]) <= 12 for k in range(3))
    return hits > total * 0.3


def skip_assistant(p, seconds):
    """The first boot's assistant, skipped once it is seen (Tab to «Saltar», Enter): under emulation
    it comes seconds after the desktop, and on 2026-12-10 the keys came first, opened Seguridad, and
    the assistant then sat over everything. None if it never came; whether it went."""
    end = time.time() + seconds
    while time.time() < end and not assistant_on(p.picture()):
        time.sleep(3)
    if time.time() >= end:
        return None
    p.picture("-assistant")
    press(p.q, "tab")
    press(p.q, "ret")
    end = time.time() + 60
    while time.time() < end:
        time.sleep(3)
        if not assistant_on(p.picture()):
            return True
    return False


# Where the Terminal's window opens at 1280x800 (its text, without the title).
TERMINAL = (300, 120, 980, 540)


def same_in(a, b, box):
    """Whether the part `box` (x0, y0, x1, y1) of two P6 pictures is the same."""
    (wa, _, pa), (wb, _, pb) = ppm(a), ppm(b)
    if wa != wb:
        return False
    x0, y0, x1, y1 = box
    return all(pa[(y * wa + x0) * 3:(y * wa + x1) * 3] == pb[(y * wb + x0) * 3:(y * wb + x1) * 3] for y in range(y0, y1))


def typed_in_terminal(p, line, seconds=300):
    """`line` typed into the Terminal, and waited for until it has all come out: under emulation the
    Terminal echoes a key a second or so (each goes through WebKit, serve.py and the pty), and on
    2026-12-10 the keys that followed went into its queue instead of to the desktop. Its part of the
    screen, two pictures 3 s apart the same (the clock and the counts elsewhere change by themselves)."""
    type_text(p.q, line)
    end, last = time.time() + seconds, None
    while time.time() < end:
        shot = p.picture()
        if last and same_in(last, shot, TERMINAL):
            return True
        last = shot
        time.sleep(3)
    return False


def measured(what, seconds):
    """One line of N14.10's measures, for n14.sh to gather."""
    told = f"{seconds:.0f} s" if seconds is not None else "never"
    print(f"[n14] N14.10: {what}: {told}", flush=True)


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
    asked = time.time()
    made = wait_for(p, "HELIX-KERNEL: accounts: the first person, marta, made at the first boot", 300)
    p.check("N14.2 the first person is made at the greeter", made)
    shown = until_desktop(p, 300)
    measured("the first boot, from her Enter to her desktop", None if shown is None else time.time() - asked)
    time.sleep(max(0, 60 - (time.time() - asked)))
    p.picture("-entered")


def write_note(p, word="hola-n14"):
    """N14.8: a word in the quick note (N13's way: the tablet on it, a click, the keys). The
    click goes to the middle of the note's box: above it is the immune system's card, which is
    taller while it watches (its counts, a row more) than while it learns; at y 420 the click fell
    on the card's edge, and the word went nowhere (2026-12-10)."""
    w, h = 1280, 800
    at = (w - 160, 490)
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


def power_off(p, what="N14.8 (development): the machine powers off from the start menu", word="apagar"):
    """«Apagar» from the start menu, confirmed with Enter; the machine must go by itself.

    The machine may go on the first Enter or wait for the confirmation, so QMP dying while it is
    asked is the machine having gone already, not a failure: what is checked below is that it went
    (on 2026-12-07 the pipe broke on the confirming Enter, with the machine already powering off).
    """
    try:
        press(p.q, "meta_l")
        time.sleep(4)
        type_text(p.q, word + "\n")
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
    t0 = time.time()
    p.check("the first boot learns", wait_for(p, "HELIX-IMMUNE: the first boot: learning", 600))
    p.check("the greeter", greeter(p, 1800))
    if image:
        measured("the first boot, to the assistant (the login screen with nobody)", getattr(p, "greeter_at", t0) - t0)
    (first_person if image else enter_as_ana)(p)
    p.check("the first boot's assistant comes and is skipped", skip_assistant(p, 180) is True)
    p.picture("-skipped")
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.picture("-learned")
    p.check("what was learned is kept", kept and "is kept in /home/.helix/immune" in text(p.serial))
    write_note_and_power_off(p)


def lock_and_unlock(p, password, desktop):
    """N14.4: Super+L locks; the person's password opens it again (L1's way). Unlocking draws the
    desktop again, which under emulation takes a while: the picture is taken once it is as it was
    (up to 3 minutes), and only the clock, the counts and the note's focus may differ."""
    press(p.q, "meta_l", "l")
    time.sleep(8)
    locked = p.picture("-locked")
    hidden = different(desktop, locked)
    p.check("N14.4: Super+L locks the desktop", hidden > 0.1, f"({hidden * 100:.0f} % of the screen is not what it was)")
    type_text(p.q, password + "\n")
    # What is checked is what is waited for: the desktop as it was. A desktop still being drawn
    # can stay still for 5 s on a busy machine (seen on 2026-12-10: the shell with no clock, no
    # dock and an empty note), so stillness alone (until_desktop) is not enough.
    end = time.time() + 180
    while time.time() < end and different(desktop, p.picture()) >= 0.1:
        time.sleep(5)
    back = different(desktop, p.picture("-unlocked"))
    p.check("N14.4: her password unlocks it", back < 0.1,
            f"({back * 100:.0f} % of the screen is not what it was before locking)")


def logout_and_enter(p, enter):
    """N14.4: «cerrar sesión» from the start menu, confirmed with Enter; the login screen comes
    back, and she enters again."""
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "cerrar sesion\n")
    time.sleep(4)
    p.picture("-logout-asked")
    press(p.q, "ret")
    p.check("N14.4: closing the session brings the login screen back", greeter(p, 600))
    enter(p)
    p.check("N14.4: she enters again", kind(p.picture("-entered-again")) != "greeter")


# Where the Terminal leaves /proc/helix/tasks for the host to read after the boot (N14.4's
# activity), and what the desktop's page is told (N14.6): in the person's home, on the data volume.
TASKS = "n14-tareas.txt"
STATE = "n14-estado.json"


def second(p, seconds, image=False, restart=False):
    """A boot that watches from the start with what the first one kept: N14.4's use of the desktop
    (E2 of N13, lock and unlock, log out and in again) with nobody above "log", then N14.5's
    intruder, and the machine powered off from the start menu."""
    t0 = time.time()
    p.check("the next boot watches with what was kept",
            wait_for(p, "HELIX-IMMUNE: Linux: watching with what this machine learned", 600))
    p.check("the greeter", greeter(p, 1800))
    measured("a normal boot, to the login screen", getattr(p, "greeter_at", t0) - t0)
    said_before = len(re.findall(r"HELIX-KERNEL: immune:", serial_text(p)))
    enter, password = (enter_as_marta, "puerta-marta") if image else (enter_as_ana, "puerta-ana")
    enter(p)
    skip_assistant(p, 20)  # only if it comes (a first boot that never got past it)
    # E2 of N13: Archivos, then «hola» in the quick note. That the window opened is checked, and
    # not taken for granted: until 2026-12-07 the start menu's Enter went to the agent, Archivos
    # never opened, and this step passed all the same because only the escalations were counted.
    desktop = p.picture("-desktop")
    p.check("E2 of N13: the start menu opens", start_menu(p, desktop))
    type_text(p.q, "archivos\n")
    # The first time, Archivos asks for her documents (a small card, not its window): the focus is
    # on «Ahora no», and Shift+Tab, Enter is «Permitir». With the grant kept, the next boots open
    # it at once. Keys go only to what is seen: on 2026-12-10 nothing had come, and a Shift+Tab,
    # Enter pressed blindly opened Seguridad from the taskbar, which the test took for Archivos.
    shot = settled(p, desktop, 0.02, 60)
    if shot is not None and different(desktop, shot) < 0.1:
        p.picture("-archivos-asks")
        press(p.q, "shift", "tab")
        press(p.q, "ret")
        shot = settled(p, desktop, 0.1, 60)
    changed = different(desktop, shot) if shot is not None else 0.0
    p.picture("-with-archivos")
    p.check("E2 of N13: Archivos opens from the start menu", changed > 0.1,
            f"({changed * 100:.0f} % of the screen is not what it was)")
    # Closed again, by the start menu's agent, so that the desktop she locks is the one she had.
    start_menu(p, p.picture())
    type_text(p.q, "cierra archivos\n")
    time.sleep(8)
    press(p.q, "esc")
    time.sleep(3)
    write_note(p, "hola")
    lock_and_unlock(p, password, p.picture("-before-locking"))
    logout_and_enter(p, enter)
    time.sleep(max(0, min(120, seconds - (time.time() - t0) - 600)))
    p.picture("-after")
    said = [line for line in serial_text(p).splitlines() if "HELIX-KERNEL: immune:" in line]
    after = said[said_before:]
    # A registration the person's approval kept from being a measure ("immune: not done", P1 and
    # R3) says the level the engine asked for: it is not a measure, and does not count as one.
    above_log = [line for line in after
                 if "immune: not done" not in line and re.search(r"→ (watch|limit|isolate)", line)]
    for line in after:
        print(f"[n14] {line.strip()}", flush=True)
    p.check("N14.4: nobody above log while the person uses the desktop", not above_log,
            f"({len(after)} escalations, {len(above_log)} above log)")
    # The Terminal: what every task has done so far, kept in her home for the host (N14.4: there
    # was activity, and nobody is frozen). The session's processes were born when she entered
    # again, so every call they show was made during this test.
    marks = len(serial_text(p).splitlines())
    press(p.q, "meta_l")
    time.sleep(4)
    type_text(p.q, "terminal\n")
    time.sleep(30)
    typed_in_terminal(p, f"cat /proc/helix/tasks > $HOME/{TASKS}\n")
    # N14.5: an intruder, in the background so that its shell stays free when the intruder is frozen.
    typed_in_terminal(p, "linux-check intruso shell &\n")
    # Each one is waited for by what the kernel says, not for a fixed time (on 2026-12-10 the
    # machine was slow, and the block came after the test had looked). The reverse shell is its
    # own process, the first linux-check the kernel names after the order: the engine must
    # escalate that one (on 2026-12-10 the test took the second intruder's isolation for it).
    first = re.compile(r"HELIX-KERNEL: immune: pid (\d+) \(`linux-check`\)")
    end, shell_pid = time.time() + 120, None
    while time.time() < end and shell_pid is None:
        found = first.search("\n".join(serial_text(p).splitlines()[marks:]))
        shell_pid = found.group(1) if found else None
        time.sleep(3)
    shell_seen = re.compile(rf"HELIX-KERNEL: immune: pid {shell_pid} \(`[^`]*`\) \w+ → (watch|limit|isolate)")
    while time.time() < end and not shell_seen.search("\n".join(serial_text(p).splitlines()[marks:])):
        time.sleep(5)
    typed_in_terminal(p, "linux-check intruso shadow &\n")
    wait_for(p, "law: `linux-check` reading /etc/shadow BLOCKED", 180)
    time.sleep(5)
    p.picture("-intruder")
    new = serial_text(p).splitlines()[marks:]
    blocked = [line for line in new if "law: `linux-check` reading /etc/shadow BLOCKED" in line]
    shell = [line for line in new if shell_pid is not None and shell_seen.search(line)
             and "immune: not done" not in line]
    for line in blocked + shell:
        print(f"[n14] {line.strip()}", flush=True)
    p.check("N14.5: the law blocks reading /etc/shadow", bool(blocked))
    p.check("N14.5: the engine escalates the reverse shell", bool(shell))
    # N14.6: what the desktop's page is told, kept in her home for the host (n14.py shown).
    # The sealed disk's interpreter is python3.12 (n13-build.sh): it has no `python3` (seen on
    # 2026-12-10, «sh: python3: not found»).
    typed_in_terminal(p, f"/usr/bin/python3.12 /usr/share/helix/ui/test/session_check.py --key-file /tmp/run-$(id -u)/key.json state > $HOME/{STATE}\n")
    time.sleep(10)
    p.picture("-state")
    # The desktop still answers: the start menu opens (the screen changes) and closes.
    quiet = p.picture("-quiet")
    press(p.q, "meta_l")
    time.sleep(6)
    opened = different(quiet, p.picture("-still"))
    p.check("N14.5: the desktop still answers", opened > 0.02, f"({opened * 100:.0f} % of the screen changed with the start menu)")
    press(p.q, "esc")
    time.sleep(3)
    if restart:
        power_off(p, "N14.8: «Reiniciar» from the start menu: the machine goes", word="reiniciar")
        p.check("N14.8: and it was a restart", "HELIX-KERNEL: power: reboot" in serial_text(p))
    else:
        power_off(p, "N14.8: the machine powers off from the start menu")
        p.check("N14.8: and it was a power off (S5)", "HELIX-KERNEL: power: off" in serial_text(p))


def shown(state_path, serial_path):
    """N14.6, from what the desktop's page was told after N14.5 (/state, through the person's
    serve.py) and what the kernel said on its serial port: it is connected, watching, with the
    calls it has seen and the law's blocks; and the two measures of N14.5 are there with the
    kernel's own explanation."""
    import json
    bad = []
    try:
        got = json.load(open(state_path, encoding="utf-8"))
    except (OSError, ValueError) as why:
        print(f"[n14] N14.6: no state to read: {why}")
        return 1
    live = got.get("state") or {}
    status = live.get("status") or {}
    counters = status.get("counters") or {}
    print(f"[n14] N14.6: /state {got.get('status')}: connected {live.get('connected')}, kernel {live.get('kernel')}, "
          f"counters {counters}")
    if got.get("status") != 200 or not live.get("connected"):
        bad.append("the page is not connected")
    if "watching" not in (live.get("kernel") or {}).values() or live.get("learning"):
        bad.append("the page is not told that it watches")
    if not counters.get("syscalls"):
        bad.append("no calls seen")
    if not counters.get("policy_blocks"):
        bad.append("no block of the law counted")
    serial = open(serial_path, "rb").read().decode("utf-8", "replace")
    audit = live.get("audit") or []
    law = [e for e in audit if e.get("kind") == "policy" and "/etc/shadow" in e.get("text", "")]
    engine = [e for e in audit if e.get("kind") == "escalation" and e.get("program") == "linux-check"
              and e.get("level") in ("watch", "limit", "isolate")]
    for what, found in (("the law's block of /etc/shadow", law), ("the engine's measure on the reverse shell", engine)):
        same = [e for e in found if e["text"] and e["text"] in serial]
        print(f"[n14] N14.6: {what}: {len(found)} in the page, {len(same)} with the kernel's words"
              + (f": {same[0]['text'][:160]}" if same else ""))
        if not same:
            bad.append(f"{what} is not shown with the kernel's explanation")
    print(f"[n14] N14.6: the desktop shows the kernel's immune system: {'yes' if not bad else 'NO (' + '; '.join(bad) + ')'}")
    return 0 if not bad else 1


def activity(path):
    """N14.4, from what the Terminal kept of /proc/helix/tasks: the web process and the desktop's
    server made calls during the test, and no task is frozen or limited but the intruder's."""
    rows = [line.split() for line in open(path, encoding="utf-8", errors="replace").read().splitlines()
            if line and not line.startswith("#")]
    rows = [r for r in rows if len(r) == 6 and r[5].isdigit()]
    bad = []
    if not rows:
        bad.append("no task is listed")
    for what, mine in (("the web process", lambda n: n.startswith("WebKitWebProc")),
                       ("the desktop's server", lambda n: n.startswith("python"))):
        tasks = [r for r in rows if mine(r[1]) and r[4] != "ended"]
        calls = sum(int(r[5]) for r in tasks)
        print(f"[n14] N14.4: {what}: {len(tasks)} tasks, {calls} calls, {sorted(set(r[4] for r in tasks))}")
        if not tasks or calls == 0:
            bad.append(f"{what} made no call")
    held = [f"{r[0]} {r[1]} {r[4]}" for r in rows if r[4] in ("frozen", "limited")]
    if held:
        bad.append(f"tasks restrained before the intruder: {', '.join(held)}")
    print(f"[n14] N14.4: there was activity, and nobody restrained: {'yes' if not bad else 'NO (' + '; '.join(bad) + ')'}")
    return 0 if not bad else 1


def main(boot, qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, f"n14-{boot}")
    p.off = False
    if boot.startswith("1"):
        first(p, seconds, image=boot.endswith("i"))
    else:
        second(p, seconds, image=boot.endswith("i"), restart=boot.startswith("3"))
    if not p.off:
        p.q.call("quit")
    print(f"[n14] boot {boot}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "activity":
        sys.exit(activity(sys.argv[2]))
    if len(sys.argv) == 4 and sys.argv[1] == "shown":
        sys.exit(shown(sys.argv[2], sys.argv[3]))
    if len(sys.argv) >= 5 and sys.argv[1] in ("1", "2", "3", "1i", "2i", "3i"):
        sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
    print(__doc__)
    sys.exit(2)
