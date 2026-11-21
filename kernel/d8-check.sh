#!/usr/bin/env bash
# ampliacion.md, D8.2: what the host says of a FAT32 stick Hélix wrote, with its own tools (dosfstools
# and mtools, in helix-os-builder): fsck.fat -n has nothing to say but its two lines (its version, and
# the files and clusters), and the files and folders mtools copies out are, path for path, the ones
# of the list (a line "path<TAB>sha256" for each file, "path/" for each folder).
#   bash /k/d8-check.sh <image> <list>
set -uo pipefail
img=$1
expect=$2
# Short names read as Linux reads them (codepage=437), not as mtools by default (850).
echo "default_codepage=437" > /tmp/d8-mtoolsrc
export LANG=C.UTF-8 LC_ALL=C.UTF-8 MTOOLS_SKIP_CHECK=1 MTOOLSRC=/tmp/d8-mtoolsrc
fail=0
said=$(fsck.fat -n "$img" 2>&1)
code=$?
echo "$said" | sed "s/^/  [host] fsck.fat -n: /"
if [ "$code" != 0 ] || [ "$(echo "$said" | grep -c .)" != 2 ]; then
  echo "  [host] fsck.fat found something (exit $code)"
  fail=1
fi
rm -rf /tmp/d8-out && mkdir /tmp/d8-out
mcopy -i "$img" -s -n -Q "::*" /tmp/d8-out/ 2> /tmp/d8-mcopy.txt || { cat /tmp/d8-mcopy.txt; fail=1; }
python3 - /tmp/d8-out "$expect" << 'EOF' || fail=1
import hashlib, os, sys
root, expect = sys.argv[1], sys.argv[2]
found = []
for top, dirs, files in os.walk(root):
    for d in dirs:
        found.append(os.path.relpath(os.path.join(top, d), root) + "/")
    for f in files:
        full = os.path.join(top, f)
        found.append(os.path.relpath(full, root) + "\t" + hashlib.sha256(open(full, "rb").read()).hexdigest())
want = [l for l in open(expect, encoding="utf-8").read().split("\n") if l]
found.sort()
want.sort()
same = found == want
print(f"  [host] mtools copies out {len(found)} files and folders; the list has {len(want)}: {'the same' if same else 'NOT the same'}")
if not same:
    for l in sorted(set(found) - set(want))[:10]:
        print(f"  [host]   on the stick, not in the list: {l[:150]}")
    for l in sorted(set(want) - set(found))[:10]:
        print(f"  [host]   in the list, not on the stick: {l[:150]}")
sys.exit(0 if same else 1)
EOF
[ "$fail" = 0 ]
