#!/usr/bin/env python3
"""docs/nucleo.md, N21: the rescue, for kernel/n21.sh, by QMP, with the standard library only. The
firmware has Secure Boot on with the test keys (os/keys.sh); the disk is an installed one with
version 1 in slot A and version 2 written into slot B (helix-install --apply-update), nuria its person.

  n21.py up <qmp> <serial> <folder> [seconds]
      version 2 in slot B, on trial: nuria enters, the machine's first boot learns, she writes a note,
      and version 2 comes up well (N21.1: its tries back). «Apagar».
  n21.py back <qmp> <serial> <folder> [seconds]
      N21.1: a byte changed in /usr/bin/helix-display of slot B: version 2, which came up well before,
      does not now; the machine restarts itself, and after three tries version 1 in slot A starts and
      says so. No fourth try of B. nuria enters. «Apagar».
  n21.py rescue <qmp> <serial> <folder> [seconds]
      N21.3 and N21.4: the same byte changed in slot A too: after A's tries, the rescue starts by
      itself, says what each slot has, refuses the unsigned update disk, offers version 2 and waits
      without restarting; approved at nuria's console, it writes version 2 and restarts into it,
      which comes up well and says the rescue wrote it. nuria enters. «Apagar».
"""
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person  # noqa: E402
from n14 import power_off, serial_text, skip_assistant, wait_for, write_note  # noqa: E402
from n19 import decide, enter  # noqa: E402

CHANGED = "/usr/bin/helix-display"


def up(p, seconds):
    trial = wait_for(p, "HELIX-KERNEL: slots: booted from slot B (version 2); the good one is A", 900)
    p.check("version 2, written into slot B, boots on trial", trial)
    if not enter(p):
        return
    p.check("her first session's welcome assistant comes and is skipped", skip_assistant(p, 180) is True)
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.check("the machine's first boot learns, and keeps what it learned", kept and "is kept in" in serial_text(p))
    write_note(p, "antes-del-rescate")
    good = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot B) came up well: it is the good one", seconds)
    p.check("version 2 comes up well (its tries back: the host reads them)", good)
    power_off(p, "she powers the machine off from the start menu")


def back(p, seconds):
    went = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot B) came up well before, and no longer does: it used up "
                       "its tries: on version 1 (slot A) by itself", seconds)
    text = serial_text(p)
    tries = text.count("helix-boot: slots: booting slot B (version 2)")
    restarts = text.count("HELIX-KERNEL: slots: slot B did not come up well")
    p.check("N21.1: the changed file is found when it is read",
            f"HELIX-KERNEL: seal: {CHANGED} does not match the SHA-256 its inode keeps" in text)
    p.check("N21.1: version 2 is tried three times, the machine restarting itself after each, and no fourth",
            tries == 3 and restarts == 3, f"({tries} tries, {restarts} restarts)")
    p.check("N21.1: then version 1 in slot A starts by itself, and says version 2 came up well before", went)
    if not enter(p):
        return
    good = wait_for(p, "HELIX-KERNEL: slots: version 1 (slot A) came up well: it is the good one", seconds)
    p.check("version 1 comes up well", good)
    power_off(p, "she powers the machine off from the start menu")


def rescue(p, seconds):
    began = wait_for(p, "HELIX-RESCUE: no slot has a try left, or a kernel the loader could start: this is the rescue",
                     seconds)
    p.check("N21.3: after slot A's tries too, the rescue starts by itself", began)
    if not began:
        return
    asked = wait_for(p, "HELIX-RESCUE: rescue: to write version 2 into slot", seconds)
    p.check("N21.4: the rescue finds an update it can write, and asks the person", asked)
    text = serial_text(p)
    tries = text.count("helix-boot: slots: booting slot A (version 1)")
    p.check("N21.3: slot A is tried three times first, and B not at all",
            tries == 3 and "booting slot B" not in text, f"({tries} tries of A)")
    p.check("N21.3: the rescue mounts no slot nor the data volume",
            "watching with what this machine learned" not in text.split("this is the rescue")[-1])
    for slot, version in (("A", 1), ("B", 2)):
        said = [f"rescue: slot {slot}: version {version}, which came up well before; 0 tries left",
                f"rescue: slot {slot}: its kernel is signed by a key of the firmware's db",
                f"rescue: slot {slot}: its image does not match its seal: {CHANGED} changed"]
        for line in said:
            p.check(f"N21.3: the rescue says «{line}»", f"HELIX-RESCUE: {line}" in text)
    p.check("N21.4: the unsigned update disk is refused, saying why",
            re.search(r"HELIX-RESCUE: rescue: disk \d+: not an update that can go in: .*not signed", text) is not None)
    p.check("N21.4: version 2 is offered, into slot A (the older of two slots that are not whole)",
            re.search(r"HELIX-RESCUE: rescue: disk \d+: version 2, which can go into slot A", text) is not None
            and "rescue: to write version 2 into slot A" in text)
    # It waits for the person, and does not restart by itself.
    boots = text.count("helix-boot: slots:")
    time.sleep(90)
    p.check("N21.3: the rescue waits without restarting", serial_text(p).count("helix-boot: slots:") == boots)
    p.picture("-rescue")
    if not decide(p, 1):
        return
    written = wait_for(p, "HELIX-RESCUE: a slot was written: restarting into it", seconds)
    p.check("N21.4: approved, the rescue checks version 2 whole, writes it and restarts", written)
    said = wait_for(p, "HELIX-KERNEL: slots: version 2 was written into slot A by the rescue", 1800)
    p.check("N21.4: version 2 starts from slot A, and says the rescue wrote it", said)
    if not enter(p):
        return
    good = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot A) came up well: it is the good one", seconds)
    p.check("N21.4: version 2 comes up well from slot A", good)
    p.check("N19.3: what nuria's machine learned is still hers (it watches, it does not learn again)",
            "watching with what this machine learned" in serial_text(p).split("a slot was written: restarting into it")[-1])
    power_off(p, "she powers the machine off from the start menu")


def main(what, qmp, serial, folder, seconds):
    p = Person(qmp, serial, folder, f"n21-{what}")
    p.off = False
    steps = {"up": up, "back": back, "rescue": rescue}
    if what not in steps:
        print(__doc__)
        return 2
    steps[what](p, seconds)
    if not p.off:
        p.q.call("quit")
    print(f"[n21] {what}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) < 5:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]) if len(sys.argv) > 5 else 3600))
