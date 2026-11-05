#!/usr/bin/env bash
# Hito B (docs/sistema.md): boots Hélix Live with an empty second disk and the
# helix.install credential, so it installs itself there and powers off; then boots the
# installed disk and runs the hito A checks on it. Hito J: the installed disk is read from
# outside first (the same layout as Hélix Live's). Hito K, with Secure Boot: the installed disk
# boots with the live disk still in the machine, and the live disk with the installed one; each
# has to boot its own slot (K3).
#   install-test.sh <live image> <out dir>
set -uo pipefail

LIVE=$1
OUT=$2
HERE=$(dirname "$0")
TARGET=/work/installed.img
. "$HERE/firmware.sh"
firmware "/tmp/ovmf-vars-$$.fd"
mkdir -p "$OUT"
rm -f "$TARGET"
# Two slots as big as the live one, and Datos (hito J).
truncate -s 8G "$TARGET"
LOG=$OUT/install-serial.log
: > "$LOG"

echo "[install] $(date +%T) live disk + empty disk, installing onto /dev/vdb"
timeout 45m qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
  -drive file="$LIVE",format=raw,if=virtio -drive file="$TARGET",format=raw,if=virtio \
  -smbios type=11,value=io.systemd.credential:helix.install=/dev/vdb \
  -nic none -display none -serial file:"$LOG" -no-reboot
grep -a "helix-install:\|HELIX-INSTALL" "$LOG" | sed 's/\r//'
if ! grep -aq "HELIX-INSTALL: DONE" "$LOG"; then
  echo "[install] the installer did not finish"
  echo fail > "$OUT/install-result.txt"
  exit 1
fi

# Hito J: the same disk as Hélix Live's, read from outside before it boots.
python3 "$HERE/update-judge.py" installed "$TARGET" "$OUT/installed-disk.json"
layout=$?

echo "[install] $(date +%T) booting the installed disk, with the live disk in the machine too (K3)"
ALSO=$LIVE bash "$HERE/boot-test.sh" "$TARGET" "$OUT/installed"
status=$?
echo "[install] $(date +%T) booting the live disk, with the installed disk in the machine too (K3)"
# Hito M: helix-updatecheck writes this boot's record after helix-boot-good, and helix-usercheck
# runs after it: USER's PASS means the record K3 reads is there.
ALSO=$TARGET CHECKS="SELFTEST BOOT-GOOD USER" bash "$HERE/boot-test.sh" "$LIVE" "$OUT/live-with-installed" 40
live=$?
python3 "$HERE/update-judge.py" own-slot "$OUT/installed/serial.log" "$TARGET" installed
own1=$?
python3 "$HERE/update-judge.py" own-slot "$OUT/live-with-installed/serial.log" "$LIVE" live
own2=$?
for s in $layout $live $own1 $own2; do [ "$s" = 0 ] || status=1; done
echo "$([ $status = 0 ] && echo pass || echo fail)" > "$OUT/install-result.txt"
exit $status
