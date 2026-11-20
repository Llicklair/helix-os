#!/usr/bin/env bash
# The test vectors of helix-get's zstd and gzip readers (tests/vectors.rs), made with the reference
# tools in the Hélix Live builder container (zstd, gzip, python3), from texts of this repository
# and from bytes made here. Each line of vectors.txt: the file, the SHA-256 and the size of what it
# holds. Run it again only to make new vectors:
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W):/r" helix-os-builder bash /r/kernel/helix-get/tests/make-vectors.sh   (from the repository)
set -euo pipefail
D=/r/kernel/helix-get/tests/data
rm -rf "$D" && mkdir -p "$D"
T=/tmp/v && rm -rf "$T" && mkdir -p "$T"
cp /r/AGENTS.md "$T/text"
# Bytes with every kind of block in them: random runs, repeats near and far, and zeros.
python3 - "$T/mixed" << 'EOF'
import random, sys
r = random.Random(1)
out = bytearray()
while len(out) < 300000:
    k = r.random()
    if k < 0.3:
        out += bytes(r.getrandbits(8) for _ in range(r.randint(1, 400)))
    elif k < 0.6 and len(out) > 10:
        start = r.randint(max(0, len(out) - 70000), len(out) - 1)
        out += out[start:start + r.randint(3, 300)]
    elif k < 0.7:
        out += bytes([r.getrandbits(8)]) * r.randint(1, 3000)
    else:
        out += bytes(r.choice(b"etaoinshrdlu ") for _ in range(r.randint(1, 200)))
open(sys.argv[1], "wb").write(out)
EOF
head -c 2000000 /dev/zero > "$T/zeros"
printf 'x' > "$T/one"
: > "$T/empty"
v() { # name, source, command
  sh -c "$3" < "$T/$2" > "$D/$1"
  echo "$1 $(sha256sum < "$T/$2" | cut -d' ' -f1) $(wc -c < "$T/$2")" >> "$D/vectors.txt"
}
v text-1.zst text "zstd -q -1 -c"
v text-19.zst text "zstd -q -19 -c"
v text-22.zst text "zstd -q --ultra -22 -c"
v text-nocheck.zst text "zstd -q -3 --no-check -c"
v mixed-3.zst mixed "zstd -q -3 -c"
v mixed-19.zst mixed "zstd -q -19 -c"
v mixed-fast.zst mixed "zstd -q --fast=5 -c"
v zeros.zst zeros "zstd -q -c"
v one.zst one "zstd -q -c"
v empty.zst empty "zstd -q -c"
v text-1.gz text "gzip -1 -n -c"
v text-9.gz text "gzip -9 -n -c"
v mixed-6.gz mixed "gzip -6 -n -c"
v zeros.gz zeros "gzip -n -c"
# Two frames, one after the other (zstd and gzip both allow it).
cat "$D/one.zst" "$D/text-1.zst" > "$D/two.zst"
echo "two.zst $(cat "$T/one" "$T/text" | sha256sum | cut -d' ' -f1) $(cat "$T/one" "$T/text" | wc -c)" >> "$D/vectors.txt"
cat "$D/zeros.gz" "$D/text-1.gz" > "$D/two.gz"
echo "two.gz $(cat "$T/zeros" "$T/text" | sha256sum | cut -d' ' -f1) $(cat "$T/zeros" "$T/text" | wc -c)" >> "$D/vectors.txt"
ls -la "$D"
