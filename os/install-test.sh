#!/usr/bin/env bash
# Hito B (docs/sistema.md): boots Hélix Live with an empty second disk and the
# helix.install credential, so it installs itself there and powers off; then boots the
# installed disk alone and runs the hito A checks on it.
#   install-test.sh <live image> <out dir>
set -uo pipefail

LIVE=$1
OUT=$2
TARGET=/work/installed.img
# UEFI firmware as two flash chips, code (read-only) and this machine's own variables:
# OVMF_CODE cannot be loaded with -bios.
CODE=/usr/share/OVMF/OVMF_CODE_4M.fd
VARS=/tmp/ovmf-vars-$$.fd
cp /usr/share/OVMF/OVMF_VARS_4M.fd "$VARS"
FIRMWARE=(-drive if=pflash,format=raw,readonly=on,file="$CODE" -drive if=pflash,format=raw,file="$VARS")
ACCEL=tcg
[ -e /dev/kvm ] && ACCEL=kvm
mkdir -p "$OUT"
rm -f "$TARGET"
# Two slots as big as the live one, and Datos (hito J).
truncate -s 8G "$TARGET"
LOG=$OUT/install-serial.log
: > "$LOG"

echo "[install] $(date +%T) live disk + empty disk, installing onto /dev/vdb"
timeout 45m qemu-system-x86_64 -machine q35,accel=$ACCEL -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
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
python3 "$(dirname "$0")/update-judge.py" installed "$TARGET" "$OUT/installed-disk.json"
layout=$?

echo "[install] $(date +%T) booting the installed disk alone"
bash "$(dirname "$0")/boot-test.sh" "$TARGET" "$OUT/installed"
status=$?
[ $layout = 0 ] || status=1
echo "$([ $status = 0 ] && echo pass || echo fail)" > "$OUT/install-result.txt"
exit $status
