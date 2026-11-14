#!/usr/bin/env bash
# ampliacion.md, B1: booting into the desktop. Runs inside the Hélix Live builder container, with
# kernel/out at /out and the kernel folder at /k, after the disk is made (with helix-session,
# kernel/desktop.d and the greeter's files; see the end of B1 in docs/ampliacion.md).
#
# Two system boots, with `system.boot` on the boot partition (the file an installed system
# carries, not a test's), the sealed disk, a data volume with /ana, QEMU's virtio keyboard (kbd0),
# the screen and its QMP; and the test file b1.boot, which tells tests_b1.rs which:
# 1. `watch`: b1.py takes pictures from the start (the boot screen, then the greeter, B1.1), and
#    then Ctrl+Alt+F2 and Ctrl+Alt+F1 (B1.2).
# 2. `no-desktop`: the kernel lets nobody claim the desktop's console, so helix-display cannot
#    start; the system ends in the terminal, which says why (B1.3).
# B1.4 is SYS, K1, U1 and P1, unchanged: `ONLY=SYS RUNS=1`, `ONLY=K1 RUNS=0`, `ONLY=U1 RUNS=0` and
# `ONLY=P1 RUNS=0 bash kernel/run.sh`.
#   bash /k/b1.sh                     (B1_TIMEOUT: each boot cut at so many seconds, 3600)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-b1
HOME_IMG=/tmp/b1-home.img
LIMIT=${B1_TIMEOUT:-3600}
fail=0
bad() {
  echo "[b1] $*"
  fail=1
}
mkdir -p "$OUT/b1"
for mode in watch no-desktop; do
  python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo system > "$ESP/HELIX/PROGRAMS/system.boot"
  echo "$mode" > "$ESP/HELIX/PROGRAMS/b1.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-b1.fd
  # Each boot's own pictures go; the other's stay, to be looked at after.
  if [ "$mode" = watch ]; then pictures="$OUT/b1/b1-[0-9]*.ppm"; else pictures="$OUT/b1/b1-fallback-*.ppm"; fi
  # shellcheck disable=SC2086
  rm -f /tmp/qmp-b1.sock "$OUT/b1-serial-$mode.log" $pictures
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-b1.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/b1-serial-$mode.log -qmp unix:/tmp/qmp-b1.sock,server=on,wait=off &
  qemu=$!
  if [ "$mode" = watch ]; then
    python3 /k/b1.py watch /tmp/qmp-b1.sock "$OUT/b1-serial-$mode.log" "$OUT/b1" "$LIMIT" || bad "$mode: the screen did not show what it had to"
  else
    python3 /k/b1.py fallback /tmp/qmp-b1.sock "$OUT/b1-serial-$mode.log" "$OUT/b1" "$LIMIT" || bad "$mode: the terminal did not say why"
  fi
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: B1\|HELIX-B1\|HELIX-BOOT\|consoles:\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/b1-serial-$mode.log" | sed "s/\r//; s/^/  /"
  echo "[b1] Hélix's boot ($mode): QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/b1-serial-$mode.log"; then
    bad "Hélix's boot ($mode) did not pass"
  fi
done
[ "$fail" = 0 ]
