#!/usr/bin/env python3
"""ampliacion.md, U1: the accounts of the sealed system, as an installer would make them, with the
standard library only.

    accounts.py [--system-only] <etc folder>

writes passwd, group and shadow there: `helix` (1000, the user of hito N10, at home in /wine)
and `ana` (1001, at home in /home/ana, on the data volume of V1), each with a group of the same
number; and `helix-system` (999, ampliacion.md B1 and L1), the system's own account, the one the
services of the system boot run as: not a person, and with no password (`!`), so nobody enters as
it. Their passwords are in Hélix's own form, PBKDF2 with HMAC-SHA256 (RFC 8018, RFC 2104):

    $helix-pbkdf2-sha256$<rounds>$<salt, 16 bytes in hex>$<key, 32 bytes in hex>

The salt comes from the user's name, so that the same disk comes out every time (kernel/run.sh
makes it so); a machine of its own would get a random one. These passwords are the test
machine's: the boot tests type them.

With --system-only, only `helix-system`: the image a person boots (docs/nucleo.md, N14.1) has no
account with a known password, and its first boot makes the first person (N14.2).
"""
import hashlib
import os
import sys

ROUNDS = 100_000
ACCOUNTS = [
    # name, uid, gecos, home, password (None: none, nobody enters)
    ("helix-system", 999, "Hélix (sistema)", "/", None),
    ("helix", 1000, "Hélix", "/wine", "puerta-helix"),
    ("ana", 1001, "Ana", "/home/ana", "puerta-ana"),
]


def hashed(name, password):
    salt = hashlib.sha256(b"helix accounts salt: " + name.encode()).digest()[:16]
    key = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, ROUNDS, 32)
    return f"$helix-pbkdf2-sha256${ROUNDS}${salt.hex()}${key.hex()}"


def main():
    args = sys.argv[1:]
    system_only = "--system-only" in args
    args = [a for a in args if a != "--system-only"]
    if len(args) != 1:
        print(__doc__)
        return 2
    etc = args[0]
    accounts = [a for a in ACCOUNTS if a[4] is None] if system_only else ACCOUNTS
    os.makedirs(etc, exist_ok=True)
    with open(os.path.join(etc, "passwd"), "w", encoding="utf-8", newline="\n") as f:
        for name, uid, gecos, home, _ in accounts:
            f.write(f"{name}:x:{uid}:{uid}:{gecos}:{home}:/bin/sh\n")
    with open(os.path.join(etc, "group"), "w", encoding="utf-8", newline="\n") as f:
        for name, uid, _, _, _ in accounts:
            f.write(f"{name}:x:{uid}:\n")
    with open(os.path.join(etc, "shadow"), "w", encoding="utf-8", newline="\n") as f:
        for name, _, _, _, password in accounts:
            f.write(f"{name}:{hashed(name, password) if password else '!'}:20400:0:99999:7:::\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
