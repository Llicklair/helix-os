#!/usr/bin/env python3
"""ampliacion.md, V1: the host's side of kernel/v1.sh, with the standard library only.

  v1.py host <tree folder>
      What the host finds of /home/ana in the data volume's tree (helixfs.py --check --tree), in
      the lines `linux-check casa` says at its end: "V1 end: ...".
  v1.py chain <serial log before> <serial log after>
      The "V1 end:" lines of a boot are the "V1 start:" lines of the next.
  v1.py compare <hélix serial> <linux serial>
      Every line starting with "V1 " the same on both, in the same order.
  v1.py lines <serial log> <prefix>
      The lines of a log that start with the prefix, without their CR.
Each but `host` exits with 0 only if what it says holds.
"""
import os
import sys

ANA = "/home/ana"


def lines(path, prefix="V1 "):
    out = []
    for raw in open(path, "rb").read().split(b"\n"):
        line = raw.strip(b"\r").decode("latin-1")
        if line.startswith(prefix):
            out.append(line)
    return out


def host(tree):
    folder = os.path.join(tree, "ana")
    if not os.path.isdir(folder):
        print(f"V1 end: no {ANA} (errno 2)")
        return 0
    names = sorted(os.listdir(folder))
    print(f"V1 end: {ANA} has {len(names)} file(s)")
    for name in names:
        data = open(os.path.join(folder, name), "rb").read()
        text = data.decode("utf-8", "replace").replace("\n", "|")
        print(f"V1 end: {name}, {len(data)} bytes: {text}")
    return 0


def chain(before, after):
    ended = [line.replace("V1 end:", "V1 start:", 1) for line in lines(before, "V1 end:")]
    started = lines(after, "V1 start:")
    same = ended == started and len(started) > 0
    print(f"[v1] the boot after starts with what the one before ended with ({len(started)} lines): {'yes' if same else 'NO'}")
    if not same:
        for line in ended:
            print(f"[v1]   ended:   {line}")
        for line in started:
            print(f"[v1]   started: {line}")
    return 0 if same else 1


def compare(helix_log, linux_log):
    a, b = lines(helix_log), lines(linux_log)
    same = a == b and len(a) > 0
    print(f"[v1] the {len(a)} lines \"V1 ...\" of Hélix and the {len(b)} of Linux are the same: {'yes' if same else 'NO'}")
    if not same:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print(f"[v1]   first difference, line {i + 1}: Hélix {a[i] if i < len(a) else '(none)'!r}, Linux {b[i] if i < len(b) else '(none)'!r}")
    return 0 if same else 1


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "host":
        return host(sys.argv[2])
    if len(sys.argv) == 4 and sys.argv[1] == "chain":
        return chain(sys.argv[2], sys.argv[3])
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(sys.argv[2], sys.argv[3])
    if len(sys.argv) == 4 and sys.argv[1] == "lines":
        for line in lines(sys.argv[2], sys.argv[3]):
            print(line)
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
