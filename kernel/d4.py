#!/usr/bin/env python3
"""ampliacion.md, D4: the host's side of kernel/d4.sh, with the standard library only.

  d4.py compare <hélix serial> <linux serial>
      Every line starting with "D4 " the same on both, in the same order. Exits with 0 only if
      they are.
  d4.py signal <wav> [--server]
      The signal linux-check sonido plays (98304 frames) is in the WAV QEMU made of what the
      device played, whole, sample for sample, without a gap. With --server, after it, the
      sound server's: the first signal alone, then the sum of both, then the second alone,
      sample for sample.

The signals are linux-check's (d4.rs): xorshift32 from a seed, (x % 16001) - 8000, never 0.
"""
import array
import sys

SIGNAL = (0x5EED0001, 98_304)
A = (0x5EED000A, 144_000)
B = (0x5EED000B, 144_000)
# Samples searched for to find where a signal starts.
PROBE = 256


def signal(seed_frames):
    seed, frames = seed_frames
    x = seed
    out = array.array("h")
    for _ in range(frames * 2):
        x ^= (x << 13) & 0xFFFFFFFF
        x ^= x >> 17
        x ^= (x << 5) & 0xFFFFFFFF
        v = x % 16001 - 8000
        out.append(v if v != 0 else 1)
    return out


def samples(path):
    """The WAV's samples: what follows its "data" chunk's header, whatever size the header says
    (QEMU may end before it writes the sizes)."""
    data = open(path, "rb").read()
    at = data.find(b"data", 12)
    if data[:4] != b"RIFF" or at < 0:
        raise SystemExit(f"[d4] {path}: not a WAV")
    body = data[at + 8 :]
    body = body[: len(body) // 4 * 4]
    s = array.array("h")
    s.frombytes(body)
    return s


def find(hay, needle, start=0):
    """Where `needle` starts in `hay`, from sample `start`, at a frame (two samples): its first
    PROBE samples, then the whole of it; -1 if it is not there whole."""
    h, n = hay.tobytes(), needle.tobytes()
    at = start * 2
    while True:
        at = h.find(n[: PROBE * 2], at)
        if at < 0:
            return -1
        if at % 4 == 0:
            return at // 2
        at += 2


def whole(hay, at, needle):
    return hay[at : at + len(needle)] == needle


def compare(helix, linux):
    def lines(path):
        text = open(path, "rb").read().decode("utf-8", "replace").replace("\r", "")
        return [line for line in text.split("\n") if line.startswith("D4 ")]

    h, lx = lines(helix), lines(linux)
    for i in range(max(len(h), len(lx))):
        a = h[i] if i < len(h) else "(none)"
        b = lx[i] if i < len(lx) else "(none)"
        if a != b:
            print(f"[d4] line {i + 1}: Hélix {a!r}, Linux {b!r}")
    same = h == lx and len(h) > 0
    print(f'[d4] the {len(h)} lines "D4 ..." of Hélix and the {len(lx)} of Linux are the same: {"yes" if same else "no"}')
    for line in lx:
        print(f"  {line}")
    return 0 if same else 1


def check_signal(path, server):
    w = samples(path)
    s = signal(SIGNAL)
    at = find(w, s)
    good = at >= 0 and whole(w, at, s)
    where = f"from frame {at // 2}" if at >= 0 else "its start not found"
    print(f"[d4] {path}: {len(w) // 2} frames; the signal's {len(s) // 2}, whole and in order ({where}): {'yes' if good else 'no'}")
    if not good:
        return 1
    if not server:
        return 0
    a, b = signal(A), signal(B)
    pa = find(w, a, at + len(s))
    if pa < 0:
        print("[d4] the server's first signal: its start not found")
        return 1
    # What is left once the first is taken away: the second, from where it started.
    rest = array.array("h", (w[pa + i] - a[i] if pa + i < len(w) else 0 for i in range(len(a))))
    pb = next((i for i, v in enumerate(rest) if v != 0), -1)
    if pb < 0 or pb % 2 != 0:
        print(f"[d4] the server's second signal: its start not found in the first's ({pb})")
        return 1
    overlap = len(a) - pb
    mixed = rest[pb:] == b[:overlap]
    alone = w[pa + len(a) : pa + len(a) + len(b) - overlap] == b[overlap:]
    print(
        f"[d4] the server: the first signal from frame {pa // 2}, the second from {(pa + pb) // 2} "
        f"({pb // 2} frames later); the first alone, both added, then the second alone, "
        f"sample for sample: {'yes' if mixed and alone else 'no'} (the sum {'yes' if mixed else 'no'}, "
        f"the second's end {'yes' if alone else 'no'})"
    )
    return 0 if mixed and alone else 1


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "compare":
        return compare(sys.argv[2], sys.argv[3])
    if len(sys.argv) >= 3 and sys.argv[1] == "signal":
        return check_signal(sys.argv[2], "--server" in sys.argv[3:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
