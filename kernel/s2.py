#!/usr/bin/env python3
"""ampliacion.md, S2.1: what QEMU recorded of kernel/s2.sh's sound, with the standard library only.

  s2.py volume <wav>
      The boot played linux-check's signal A three times through helix-sound: at volume 50 (POST
      /sound), muted (helix-volume mute) and at 100. In the WAV: the signal with every sample at
      trunc(s / 2) (toward zero, ampliacion.md's rounding), whole and in order; after it, at least as
      many frames of silence as the signal has (the muted one), and nothing else but silence; and
      then the signal whole, sample for sample (the device still plays). Exits with 0 only if so.
"""
import array
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from d4 import A, find, samples, signal, whole


def volume(path):
    w = samples(path)
    a = signal(A)
    half = array.array("h", (int(v / 2) for v in a))
    at = find(w, half)
    halved = at >= 0 and whole(w, at, half)
    print(f"[s2] {path}: {len(w) // 2} frames; the signal at half (trunc(s/2)), whole: "
          f"{'yes, from frame ' + str(at // 2) if halved else 'no'}")
    if not halved:
        return 1
    after = at + len(half)
    full = find(w, a, after)
    whole_again = full >= 0 and whole(w, full, a)
    gap = w[after:full] if full >= 0 else w[after:]
    silent = all(v == 0 for v in gap)
    enough = len(gap) >= len(a)
    print(f"[s2] then {len(gap) // 2} frames, all of them silence ({'yes' if silent else 'no'}), at least the "
          f"{len(a) // 2} of the muted signal ({'yes' if enough else 'no'}); then the signal whole at 100: "
          f"{'yes, from frame ' + str(full // 2) if whole_again else 'no'}")
    return 0 if halved and silent and enough and whole_again else 1


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "volume":
        return volume(sys.argv[2])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
