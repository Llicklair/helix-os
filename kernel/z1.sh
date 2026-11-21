#!/usr/bin/env bash
# ampliacion.md, Z1: the desktop, light. Runs inside the Hélix Live builder container, with
# kernel/out at /out, the kernel folder at /k and the helix-os-work volume at /work, after the disk
# is made (kernel/run.sh with ONLY=Z1). One after the other:
# - Z1.3, Hélix: the development boot of kernel/wakes.sh (wakes.rs, the boot file wakes.boot): the
#   desktop of kernel/desktop.sh, a click in the quick note and «hola» by QMP, and how long after the
#   burst the note keeps it (wakes.py);
# - Z1.3, Linux: the same desktop and the same input on Ubuntu's 6.8 (kernel/wakes-linux.sh);
# - Z1.2: the boot of L1 (kernel/l1.sh), whose test says how long Ana's desktop took from «shell
#   loaded» to the first boot's assistant (GET /setup). Z1_L1=0 leaves it out.
# Z1.1 and Z1.4 run on the host: bash kernel/z1-host.sh, the tests of ui/ and ONLY=N13 (E1).
#   bash /k/z1.sh                     (WAKES_TIMEOUT and L1_TIMEOUT: each boot cut at so many seconds)
set -uo pipefail
OUT=/out
mkdir -p "$OUT/z1"
fail=0
# The seconds in a line of wakes.py ("... «hola» 2.3 s after the burst"), or nothing.
seconds() { grep -a "Z1.3" "$1" | tail -1 | sed -n 's/.*«hola» \([0-9.]*\) s after the burst.*/\1/p'; }
within() { [ -n "$1" ] && awk -v s="$1" -v limit="$2" 'BEGIN { exit !(s <= limit) }'; }

bash /k/wakes.sh 2>&1 | tee "$OUT/z1/helix.txt"
cp "$OUT/wakes-serial.log" "$OUT/z1/wakes-serial.log" 2> /dev/null
bash /k/wakes-linux.sh 2>&1 | tee "$OUT/z1/linux.txt"
cp "$OUT/wakes-linux.log" "$OUT/z1/wakes-linux.log" 2> /dev/null
helix=$(seconds "$OUT/z1/helix.txt")
linux=$(seconds "$OUT/z1/linux.txt")
z12=""
if [ "${Z1_L1:-1}" = 1 ]; then
  bash /k/l1.sh 2>&1 | tee "$OUT/z1/l1.txt"
  z12=$(grep -a "HELIX-L1: Z1.2:" "$OUT/l1-serial.log" | tail -1 | sed "s/\r//")
fi

echo "Z1.3 Hélix: the note keeps «hola» ${helix:-never} s after the burst (at most 5 s)"
echo "Z1.3 Linux: the note keeps «hola» ${linux:-never} s after the burst (at most 5 s)"
if within "$helix" 5 && within "$linux" 5; then
  echo "Z1.3 PASS"
else
  echo "Z1.3 FAIL"
  fail=1
fi
if [ "${Z1_L1:-1}" = 1 ]; then
  ms=$(echo "$z12" | sed -n 's/.*: \([0-9]*\) ms from «shell loaded».*/\1/p')
  echo "Z1.2: ${z12:-the L1 boot never said it}"
  if [ -n "$ms" ] && [ "$ms" -le 60000 ]; then
    echo "Z1.2 PASS"
  else
    echo "Z1.2 FAIL"
    fail=1
  fi
fi
[ "$fail" = 0 ]
