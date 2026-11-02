#!/usr/bin/env python3
"""Runs a program inside a tree as user 1000 (hito N10's research): chroot to ROOT, go to DIR,
and run PROGRAM with ARGS and only the environment Hélix gives Wine.

    run-in.py ROOT DIR PROGRAM [ARGS...]
"""
import os
import sys

ENV = {
    "HOME": "/wine",
    "PATH": "/bin",
    "WINEPREFIX": "/wine/pfx",
    "WINEDEBUG": "-all",
    "HELIX_CASO": "nueve",
}


def main():
    root, folder, program, *args = sys.argv[1:]
    os.chroot(root)
    os.chdir(folder)
    os.setgid(1000)
    os.setgroups([])
    os.setuid(1000)
    os.execve(program, [program, *args], ENV)


if __name__ == "__main__":
    main()
