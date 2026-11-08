#!/usr/bin/env python3
"""ampliacion.md, the second batch: the host's side of kernel/both.sh, standard library only.

  both.py compare <piece> <hélix serial> <linux serial>
      Every line that starts with "<piece> " the same on both, in the same order; they are
      shown, and any that differ. Exits with 0 only if they are the same.
"""
import re
import sys

# The firmware's terminal codes (OVMF clears its screen on the serial port too), which can land
# in front of the first line.
CODES = re.compile(r"\x1b\[[0-9;=?]*[A-Za-z]")


def lines(path, piece):
    text = CODES.sub("", open(path, "rb").read().decode("utf-8", "replace").replace("\r", ""))
    return [line for line in text.split("\n") if line.startswith(piece + " ")]


def compare(piece, helix, linux):
    h, lx = lines(helix, piece), lines(linux, piece)
    for i in range(max(len(h), len(lx))):
        a = h[i] if i < len(h) else "(none)"
        b = lx[i] if i < len(lx) else "(none)"
        if a != b:
            print(f"[both] line {i + 1}: Hélix {a!r}, Linux {b!r}")
    same = h == lx and len(h) > 0
    print(f'[both] the {len(h)} lines "{piece} ..." of Hélix and the {len(lx)} of Linux are the same: {"yes" if same else "no"}')
    for line in lx:
        print(f"  {line}")
    return 0 if same else 1


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "compare":
        sys.exit(compare(sys.argv[2], sys.argv[3], sys.argv[4]))
    print(__doc__)
    sys.exit(2)
