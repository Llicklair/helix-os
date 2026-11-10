#!/usr/bin/env python3
"""ampliacion.md, U1: the person at helix-term's login, for kernel/u1.sh, with the standard
library only, and kernel/k1.py's way of typing by QMP and reading the screen.

  u1.py person <qmp socket> <serial log> <folder> <boot> [seconds]
      When the boot says "HELIX-U1: ready": in boot 1, ana with a wrong password ("Login
      incorrect"); ana with hers, and `id`; `cat /etc/shadow` and `cat /tmp/de-helix`
      ("Permission denied"); `ls -ld /home/ana`; a file in her home, kept with `sync`; `exit`, and
      "login:" again. In boot 2, ana finds her file, still hers. Last, helix enters and types
      `touch /tmp/u1.done`, which ends the boot. Exits with 0 only if every check passed.
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from k1 import Person, last, type_text  # noqa: E402
from n12 import Qmp, wait_for  # noqa: E402

PASSWORDS = {"ana": "puerta-ana", "helix": "puerta-helix"}


def until(p, test, seconds=30):
    """The screen, read again until `test` says yes of it, at most so many seconds."""
    start = time.time()
    lines = p.screen()
    while not test(lines) and time.time() - start < seconds:
        time.sleep(1)
        lines = p.screen()
    return lines


def enter(p, q, user, password):
    """Types the user and the password at "login:": the screen after."""
    until(p, lambda l: last(l).endswith("login:"))
    type_text(q, user + "\n")
    until(p, lambda l: last(l).endswith("Password:"))
    type_text(q, password + "\n")
    return until(p, lambda l: last(l) == "$" or last(l).endswith("login:"), 40)


def run(p, q, command, seconds=4):
    type_text(q, command + "\n")
    time.sleep(seconds)
    return p.screen()


def after(lines, command):
    """The lines after the last one that typed `command`."""
    typed = [i for i, line in enumerate(lines) if line == "$ " + command]
    return lines[typed[-1] + 1:] if typed else []


def person(qmp, serial, folder, boot, seconds=1800):
    if not wait_for(serial, "HELIX-U1: ready", seconds):
        print("[u1] the boot never said it was ready")
        return 1
    q = Qmp(qmp)
    p = Person(q, folder)
    checks = 0
    if boot == 1:
        lines = enter(p, q, "ana", "mal")
        p.check("a wrong password: Login incorrect, and login: again",
                "Login incorrect" in lines and last(lines).endswith("login:"), lines)
        lines = enter(p, q, "ana", PASSWORDS["ana"])
        p.check("ana enters with hers: the prompt", last(lines) == "$", lines)
        lines = run(p, q, "id")
        p.check("id: uid=1001(ana) gid=1001(ana) groups=1001(ana)",
                "uid=1001(ana) gid=1001(ana) groups=1001(ana)" in after(lines, "id"), lines)
        lines = run(p, q, "cat /etc/shadow")
        p.check("cat /etc/shadow: Permission denied",
                any("Permission denied" in line for line in after(lines, "cat /etc/shadow")), lines)
        lines = run(p, q, "cat /tmp/de-helix")
        p.check("cat /tmp/de-helix (helix's, 0600): Permission denied",
                any("Permission denied" in line for line in after(lines, "cat /tmp/de-helix")), lines)
        lines = run(p, q, "ls -ld /home/ana")
        seen = after(lines, "ls -ld /home/ana")
        p.check("ls -ld /home/ana: drwx------, ana's",
                any(line.startswith("drwx------") and " ana " in line for line in seen), lines)
        run(p, q, "echo hola > nota")
        lines = run(p, q, "sync; ls -l nota")
        seen = after(lines, "sync; ls -l nota")
        p.check("a file she makes at home: -rw-r--r--, ana's",
                any(line.startswith("-rw-r--r--") and " ana " in line for line in seen), lines)
        checks = 7
    else:
        lines = enter(p, q, "ana", PASSWORDS["ana"])
        p.check("ana enters with hers: the prompt", last(lines) == "$", lines)
        lines = run(p, q, "cat nota; ls -l nota")
        seen = after(lines, "cat nota; ls -l nota")
        p.check("what she made in boot 1 is there, and hers",
                "hola" in seen and any(line.startswith("-rw-r--r--") and " ana " in line for line in seen), lines)
        checks = 3
    lines = run(p, q, "exit", 5)
    p.check("exit, and login: again", last(lines).endswith("login:"), lines)
    lines = enter(p, q, "helix", PASSWORDS["helix"])
    type_text(q, "touch /tmp/u1.done\n")
    print("[u1] the last screen:")
    for line in [line for line in p.screen() if line][-14:]:
        print(f"  | {line}")
    print(f"[u1] {checks - len(p.failed)} of {checks} checks of the screen passed")
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) >= 6 and sys.argv[1] == "person":
        sys.exit(person(sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]),
                        int(sys.argv[6]) if len(sys.argv) > 6 else 1800))
    print(__doc__)
    sys.exit(2)
