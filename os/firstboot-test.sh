#!/usr/bin/env bash
# Hito C (docs/sistema.md): boots a fresh Hélix Live twice from the same disk. The first
# boot has to learn and then watch; the second must not learn again. Both have to pass
# every check of boot-test.sh (A3, C2, D2-D3, G2-G4; G4 writes on the first, reads on the
# second). A third boot asks the desktop to power the machine off (G1).
#   firstboot-test.sh <disk image> <out dir>
set -uo pipefail
DISK=$1
OUT=$2
HERE=$(dirname "$0")

echo "[firstboot] boot 1: a fresh machine"
bash "$HERE/boot-test.sh" "$DISK" "$OUT/boot1" || { echo fail > "$OUT/firstboot-result.txt"; exit 1; }
grep -aq "helix: first boot: learning" "$OUT/boot1/serial.log" || { echo "[firstboot] boot 1 did not learn"; echo fail > "$OUT/firstboot-result.txt"; exit 1; }

echo "[firstboot] boot 2: the same disk again"
bash "$HERE/boot-test.sh" "$DISK" "$OUT/boot2" || { echo fail > "$OUT/firstboot-result.txt"; exit 1; }
if grep -aq "helix: first boot: learning" "$OUT/boot2/serial.log"; then
  echo "[firstboot] boot 2 learned again: what it learned did not stay"
  echo fail > "$OUT/firstboot-result.txt"
  exit 1
fi
echo "[firstboot] boot 3: the desktop powers the machine off"
POWER=1 bash "$HERE/boot-test.sh" "$DISK" "$OUT/boot3" 20 || { echo fail > "$OUT/firstboot-result.txt"; exit 1; }
echo "[firstboot] pass: learned once, watched both times, and the desktop powered it off"
echo pass > "$OUT/firstboot-result.txt"
