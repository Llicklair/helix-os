#!/usr/bin/env python3
"""Hito N10's research (docs/nucleo.md): every path an strace -f -y -z run (successful calls
only) of Wine touched, made absolute (each process's working directory followed through
chdir and fchdir, and the *at calls' folders from strace's fd decorations), one per line.

    paths.py [--cwd DIR] TRACE... > paths.txt

DIR is where the first process of each trace starts (/ by default).
"""
import os
import re
import sys

LINE = re.compile(r"^(\d+)\s+(\w+)\((.*)\)\s+=\s+(-?\d+)(?:<([^>]*)>)?")
QUOTED = re.compile(r'"((?:[^"\\]|\\.)*)"')
FD_PATH = re.compile(r"^(-?\d+|AT_FDCWD)(?:<([^>]*)>)?")
PATH_CALLS = {
    "open": 0, "openat": 1, "stat": 0, "lstat": 0, "newfstatat": 1, "access": 0, "faccessat": 1,
    "faccessat2": 1, "readlink": 0, "readlinkat": 1, "execve": 0, "statfs": 0, "getxattr": 0,
    "lgetxattr": 0, "chdir": 0, "mkdir": 0, "mkdirat": 1, "statx": 1, "openat2": 1,
}


def unescape(s):
    return bytes(s, "utf-8").decode("unicode_escape").encode("latin-1").decode("utf-8", "replace")


def main():
    args = sys.argv[1:]
    start = "/"
    if args[:1] == ["--cwd"]:
        start, args = args[1], args[2:]
    seen = set()
    for trace in args:
        cwd = {}
        with open(trace, encoding="utf-8", errors="replace") as f:
            for raw in f:
                m = LINE.match(raw)
                if not m:
                    continue
                pid, call, given, result, decorated = m.groups()
                if decorated and call in ("open", "openat"):
                    seen.add(decorated)
                if call == "fchdir":
                    d = FD_PATH.match(given)
                    if d and d.group(2):
                        cwd[pid] = d.group(2)
                    continue
                if call in ("clone", "clone3", "fork", "vfork") and int(result) > 0:
                    cwd[result] = cwd.get(pid, start)
                    continue
                if call not in PATH_CALLS:
                    continue
                at = PATH_CALLS[call]
                parts = [p.strip() for p in given.split(", ")]
                base = cwd.get(pid, start)
                if at == 1:
                    d = FD_PATH.match(parts[0])
                    if d and d.group(1) != "AT_FDCWD" and d.group(2):
                        base = d.group(2)
                    rest = ", ".join(parts[1:])
                else:
                    rest = given
                q = QUOTED.search(rest)
                if not q:
                    continue
                path = unescape(q.group(1))
                if not path:
                    continue
                full = os.path.normpath(os.path.join(base, path))
                seen.add(full)
                if call == "chdir":
                    cwd[pid] = full
    for p in sorted(seen):
        print(p)


if __name__ == "__main__":
    main()
