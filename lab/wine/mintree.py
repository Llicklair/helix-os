#!/usr/bin/env python3
"""Hito N10's research (docs/nucleo.md): copies into DEST only what PATHS lists (paths.py's
output), each with every folder and symbolic link on its way, as it is on this machine:
the smallest tree in which the same runs of Wine can find all they found. /proc, /sys, /dev and
/tmp are left out (Hélix has none of them on its disk); so are the folders a path ends in
(made, empty, unless something in them is listed).

    mintree.py PATHS DEST
"""
import os
import shutil
import sys

LEFT_OUT = ("/proc", "/sys", "/dev", "/tmp/.wine-", "/run")


def left_out(path):
    return any(path == p or path.startswith(p.rstrip("/") + "/") or path.startswith(p) for p in LEFT_OUT)


def add(path, dest, done):
    """`path` (absolute) into `dest`: each part as it is here, each written where it really is
    (the folders on its way resolved), and what each link points to."""
    if path in done or left_out(path):
        return
    done.add(path)
    parent = os.path.dirname(path)
    if parent != path:
        add(parent, dest, done)
    if not os.path.lexists(path) or path == "/":
        return
    here = dest + os.path.join(os.path.realpath(parent), os.path.basename(path))
    if os.path.islink(path):
        if not os.path.lexists(here):
            os.symlink(os.readlink(path), here)
        add(os.path.realpath(path), dest, done)
    elif os.path.isdir(path):
        os.makedirs(here, exist_ok=True)
    elif os.path.isfile(path) and not os.path.lexists(here):
        shutil.copy2(path, here)


def main():
    paths, dest = sys.argv[1], sys.argv[2]
    done = set()
    with open(paths, encoding="utf-8") as f:
        for line in f:
            p = line.rstrip("\n")
            if p.startswith("/"):
                # Every part of it, so that links in the middle are kept.
                parts = p.split("/")
                for i in range(2, len(parts) + 1):
                    add("/".join(parts[:i]) or "/", dest, done)
    files = sum(len(f) for _, _, f in os.walk(dest))
    size = sum(os.path.getsize(os.path.join(r, n)) for r, _, fs in os.walk(dest) for n in fs if not os.path.islink(os.path.join(r, n)))
    print(f"mintree: {files} files and links, {size // (1 << 20)} MiB")


if __name__ == "__main__":
    main()
