#!/usr/bin/env python3
"""docs/nucleo.md, N20: verified boot with the person's keys, for kernel/n20.sh, by QMP, with the
standard library only. The firmware has only the person's keys (test keys, os/keys.sh) and Secure
Boot on; the disk is an installed one (version 1 in slot A, nuria its person). Each boot is a step of
the test; what the host checks between them is n20.sh's.

  n20.py first <qmp> <serial> <folder> <signer> [seconds]
      N20.1: the kernel says Secure Boot was on and who signed it. nuria enters, the first boot
      learns, she writes a note; N20.4: helix-update with disks 1 to 4 (unsigned, signed with another
      key, its header changed after signing, its kernel not signed by db), each approved and each
      refused; then disk 5 (version 2, well signed), approved and written into slot B. «Apagar».
  n20.py second <qmp> <serial> <folder> <signer> [seconds]
      version 2 on trial in slot B, its kernel checked by the loader, comes up well (N20.5). N20.3: a
      byte changed in /usr/bin/sort of slot B is found when it is read. «Apagar».
  n20.py refused <qmp> <serial> <folder> <signer> [seconds]
      N20.2: slot B's kernel is refused by the loader, which starts version 1 in slot A; the kernel
      says so. Then QEMU is quit.
  n20.py refused-about <qmp> <serial> <folder> <signer> [seconds]
      the same, and nuria enters: what «Acerca de este equipo» is told is kept in her home. «Apagar».
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from b1 import Person  # noqa: E402
from n14 import power_off, serial_text, skip_assistant, typed_in_terminal, wait_for, write_note  # noqa: E402
from n19 import ABOUT, decide, enter, terminal  # noqa: E402

REFUSALS = (
    (1, "n20-unsigned.txt"),
    (2, "n20-other.txt"),
    (3, "n20-header.txt"),
    (4, "n20-kernel.txt"),
)


def secure(p, slot, signer):
    said = (f"HELIX-KERNEL: secure boot: on: the firmware checked the loader against its db, and the loader "
            f"the kernel of slot {slot}, signed by {signer}")
    there = wait_for(p, said, 900)
    p.check(f"N20.1: Secure Boot was on, and slot {slot}'s kernel is signed by {signer!r}", there)
    return there


def first(p, signer, seconds):
    secure(p, "A", signer)
    if not enter(p):
        return
    # Her first session opens with the welcome assistant over the desktop: skipped, or the note's
    # click goes nowhere (N19's first development boot, 2026-12-11).
    p.check("her first session's welcome assistant comes and is skipped", skip_assistant(p, 180) is True)
    kept = wait_for(p, ("is kept in /home/.helix/immune", "holds for this boot only"), seconds)
    p.check("version 1's first boot learns, and keeps what it learned", kept and "is kept in" in serial_text(p))
    write_note(p, "antes-de-n20")
    terminal(p)
    # Each runs once the one before has ended; each reads its disk only once approved.
    line = "; ".join(f"helix-update {n} > $HOME/{name} 2>&1" for n, name in REFUSALS)
    typed_in_terminal(p, f"{line}; helix-update 5 > $HOME/n20-update-2.txt 2>&1\n")
    for n in range(1, 6):
        decide(p, n)
    written = wait_for(p, "HELIX-KERNEL: slots: version 2 written into slot B", seconds)
    p.check("N20.5: the well-signed version 2 is written into slot B, after the four refusals", written)
    time.sleep(10)
    power_off(p, "she powers the machine off from the start menu")


def second(p, signer, seconds):
    trial = wait_for(p, "HELIX-KERNEL: slots: booted from slot B (version 2); the good one is A", 900)
    p.check("N20.5: the next boot is of slot B, version 2, on trial", trial)
    secure(p, "B", signer)
    if not enter(p):
        return
    good = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot B) came up well: it is the good one", seconds)
    p.check("N20.5: version 2 comes up well with Secure Boot on, and is the good one", good)
    terminal(p)
    typed_in_terminal(p, "cat /usr/bin/sort > /dev/null 2> $HOME/n20-sort.txt; echo exit $? >> $HOME/n20-sort.txt\n")
    found = wait_for(p, "HELIX-KERNEL: seal: /usr/bin/sort does not match the SHA-256 its inode keeps: EIO", 300)
    p.check("N20.3: with Secure Boot on, the byte changed in /usr/bin/sort of slot B is found when read", found)
    typed_in_terminal(p, f"{ABOUT} > $HOME/n20-about-2.json\n")
    time.sleep(5)
    power_off(p, "she powers the machine off from the start menu")


def refused(p, signer, seconds, about=False):
    went = wait_for(p, "HELIX-KERNEL: slots: version 2 (slot B) has a kernel no key of the firmware's db signed: "
                       "on version 1 (slot A) by itself", min(900, seconds))
    text = serial_text(p)
    p.check("N20.2: the loader refuses slot B's kernel, and says why",
            "helix-boot: secure boot: the kernel of slot B (version 2) is refused" in text)
    p.check("N20.2: then version 1 in slot A starts, and the kernel says why", went and
            "HELIX-KERNEL: slots: booted from slot A (version 1)" in text)
    p.check("N20.2: slot B's kernel never ran", "booted from slot B" not in text)
    secure(p, "A", signer)
    if not about:
        return
    if not enter(p):
        return
    terminal(p)
    typed_in_terminal(p, f"{ABOUT} > $HOME/n20-about-refused.json\n")
    time.sleep(5)
    power_off(p, "she powers the machine off from the start menu")


def main(what, qmp, serial, folder, signer, seconds):
    p = Person(qmp, serial, folder, f"n20-{what}")
    p.off = False
    if what == "first":
        first(p, signer, seconds)
    elif what == "second":
        second(p, signer, seconds)
    elif what == "refused":
        refused(p, signer, seconds)
    elif what == "refused-about":
        refused(p, signer, seconds, about=True)
    else:
        print(__doc__)
        return 2
    if not p.off:
        p.q.call("quit")
    print(f"[n20] {what}: {p.passed} of {p.passed + len(p.failed)} checks passed", flush=True)
    return 0 if not p.failed else 1


if __name__ == "__main__":
    if len(sys.argv) < 6:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5],
                  int(sys.argv[6]) if len(sys.argv) > 6 else 3600))
