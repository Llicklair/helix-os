#!/usr/bin/env python3
"""docs/nucleo.md, N20.6: the private keys do not go out. Reads every private key of a keys' folder
made by os/keys.sh (RSA, PEM, PKCS #8 or PKCS #1) and looks byte for byte, in each file given (or in
each file git keeps, with --repository), for what would give the key away:
- its private numbers: d, p and q, big-endian, and d also little-endian (as a program's memory would
  keep it);
- three lines of its PEM text from where d is.
Prints what it found, and exits 1 if anything.

  n20-keys.py KEYS FILE...
  n20-keys.py KEYS --repository ROOT
"""
import base64
import os
import subprocess
import sys

CHUNK = 64 << 20


def der(b, i):
    """The DER element at i: (tag, its value, where the next one starts)."""
    tag, length = b[i], b[i + 1]
    i += 2
    if length & 0x80:
        n = length & 0x7F
        length = int.from_bytes(b[i:i + n], "big")
        i += n
    return tag, b[i:i + length], i + length


def elements(value):
    out, i = [], 0
    while i < len(value):
        tag, v, i = der(value, i)
        out.append((tag, v))
    return out


def rsa_numbers(pem):
    """(d, p, q) of an RSA private key in PEM, as their big-endian bytes; and its PEM body lines."""
    lines = pem.decode().strip().splitlines()
    body = [line for line in lines if not line.startswith("-----")]
    data = base64.b64decode("".join(body))
    _, top, _ = der(data, 0)
    parts = elements(top)
    if "BEGIN RSA PRIVATE KEY" not in lines[0]:
        # PKCS #8: version, the algorithm, and an octet string holding the PKCS #1 key.
        _, inner, _ = der(parts[2][1], 0)
        parts = elements(inner)
    # PKCS #1: version, n, e, d, p, q, ...
    numbers = [v.lstrip(b"\0") for _, v in parts[3:6]]
    return numbers, body


def needles(keys):
    out = []
    for name in sorted(os.listdir(keys)):
        if not name.endswith(".key"):
            continue
        (d, p, q), body = rsa_numbers(open(os.path.join(keys, name), "rb").read())
        out += [(f"{name}: d", d), (f"{name}: d, little-endian", d[::-1]), (f"{name}: p", p), (f"{name}: q", q)]
        # d starts about two fifths into the key's DER; three whole lines from there.
        at = len(body) * 2 // 5
        out += [(f"{name}: PEM line {at + k}", body[at + k].encode()) for k in range(3) if len(body[at + k]) >= 48]
    return out


def found_in(path, what):
    """The names of the needles in `what` that are in the file at `path`."""
    longest = max(len(n) for _, n in what)
    hits, tail = set(), b""
    with open(path, "rb") as f:
        while True:
            chunk = f.read(CHUNK)
            if not chunk:
                break
            window = tail + chunk
            for name, n in what:
                if name not in hits and n in window:
                    hits.add(name)
            tail = window[-(longest - 1):]
    return sorted(hits)


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    keys = argv[1]
    what = needles(keys)
    if argv[2] == "--repository":
        root = argv[3]
        listed = subprocess.run(["git", "-C", root, "ls-files", "-z"], capture_output=True, check=True).stdout
        files = [os.path.join(root, p.decode()) for p in listed.split(b"\0") if p]
        files = [p for p in files if os.path.isfile(p)]
    else:
        files = argv[2:]
    bad = 0
    for path in files:
        hits = found_in(path, what)
        if hits:
            bad += 1
            print(f"[n20-keys] {path}: {', '.join(hits)}")
    keys_n = len({name.split(':')[0] for name, _ in what})
    print(f"[n20-keys] {len(what)} pieces of {keys_n} private keys, in {len(files)} files: "
          f"{'found in ' + str(bad) if bad else 'none found'}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
