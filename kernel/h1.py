#!/usr/bin/env python3
"""ampliacion.md, H1: the host's side of kernel/h1.sh, with the standard library only.

  h1.py signal <wav> [--helix]
      The file both systems play, /tmp/h1.wav (`linux-check onda h1`: D4's signal a, then half a
      second of silence), is in the WAV QEMU made of what the HD Audio stream played: signal a
      whole, sample for sample, without a gap, and nothing but zeros after it. Before it, zeros
      too; with --helix, before it, `linux-check sonido`'s signal may be there: its samples that
      are not zero, in order, have to be the start of that signal (nothing foreign, nothing old),
      and how much of it there is is said, without counting. Exits with 0 only if so.
  h1.py same <hélix wav> <linux wav>
      Signal a, as each of the two WAVs has it, the same, sample for sample (H1.2).

The signals are linux-check's (d4.rs), made by kernel/d4.py: none of their samples is 0, so the
samples of a WAV that are not zero, in order, are all that sounded.
"""
import array
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import d4  # noqa: E402  (the signals and the WAV reader of D4)


def nonzero(samples):
    return array.array("h", (v for v in samples if v != 0))


def where(w):
    """Signal a in the WAV `w`: (where it starts, in samples, or -1; whether it is whole there)."""
    a = d4.signal(d4.A)
    at = d4.find(w, a)
    return at, at >= 0 and d4.whole(w, at, a)


def check(path, helix):
    if not os.path.exists(path):
        print(f"[h1] {path}: no WAV")
        return 1
    w = d4.samples(path)
    a = d4.signal(d4.A)
    at, whole = where(w)
    print(f"[h1] {path}: {len(w) // 2} frames; signal a's {len(a) // 2}, whole and in order "
          f"({f'from frame {at // 2}' if at >= 0 else 'its start not found'}): {'yes' if whole else 'no'}")
    if not whole:
        return 1
    after = nonzero(w[at + len(a):])
    print(f"[h1]   after it, {len(w) // 2 - (at + len(a)) // 2} frames, all zero: "
          f"{'yes' if not after else f'no ({len(after)} samples are not)'}")
    before = nonzero(w[:at])
    good = not after
    if not helix:
        print(f"[h1]   before it, {at // 2} frames, all zero: {'yes' if not before else f'no ({len(before)} samples are not)'}")
        return 0 if good and not before else 1
    s = d4.signal(d4.SIGNAL)
    prefix = before == s[: len(before)]
    told = (f"yes; {len(before) // 2} of its {len(s) // 2} frames{' (whole)' if len(before) == len(s) else ''} "
            f"(how much is said, not counted)" if prefix else f"no ({len(before)} samples are not zero)")
    print(f"[h1]   before it, what is not zero is the start of linux-check sonido's signal, in order: {told}")
    return 0 if good and prefix else 1


def same(helix, linux):
    a = d4.signal(d4.A)
    found = []
    for path in (helix, linux):
        if not os.path.exists(path):
            print(f"[h1] {path}: no WAV")
            return 1
        w = d4.samples(path)
        at, whole = where(w)
        found.append(w[at:at + len(a)] if whole else None)
    ok = found[0] is not None and found[0] == found[1] == a
    print(f"[h1] signal a, in the WAV of Hélix and in Linux's, the same and the file's, sample for sample: {'yes' if ok else 'no'}")
    return 0 if ok else 1


def main():
    if len(sys.argv) >= 3 and sys.argv[1] == "signal":
        return check(sys.argv[2], "--helix" in sys.argv[3:])
    if len(sys.argv) >= 4 and sys.argv[1] == "same":
        return same(sys.argv[2], sys.argv[3])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
