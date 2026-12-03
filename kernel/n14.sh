#!/usr/bin/env bash
# docs/nucleo.md, N14: the person's boot, learning and then watching (N14.3 and N14.4, while they
# are built: a development boot, never a batch). Runs inside the Hélix Live builder container,
# with kernel/out at /out and the kernel folder at /k, after the disk is made.
#
# Two system boots (`system.boot`, and no test file: startup::run, as a person's) of the sealed
# disk with the same data volume, empty at first (with /ana, 1001, 0700, as L1's):
#   1. the first boot learns: ana enters, skips the first boot's assistant and stays; 120 s of her
#      use later the kernel trains, keeps what it learned in /home/.helix/immune and watches;
#   2. the next boot watches from the start with what was kept; ana enters and uses the desktop,
#      and every escalation is counted (N14.4: none above "log").
#   bash /k/n14.sh                    (N14_TIMEOUT: each boot cut at so many seconds, 3600)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n14
HOME_IMG=/tmp/n14-home.img
LIMIT=${N14_TIMEOUT:-3600}
fail=0
bad() {
  echo "[n14] $*"
  fail=1
}
mkdir -p "$OUT/n14"
rm -f "$OUT"/n14/*.ppm
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 128 --folder /ana --owner /ana=1001:1001:0700 || exit 1
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo system > "$ESP/HELIX/PROGRAMS/system.boot"
for boot in 1 2; do
  serial="$OUT/n14-serial-$boot.log"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-n14.fd
  rm -f /tmp/qmp-n14.sock "$serial"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-n14.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$serial -qmp unix:/tmp/qmp-n14.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n14.py "$boot" /tmp/qmp-n14.sock "$serial" "$OUT/n14" "$LIMIT" || bad "boot $boot: the person could not do their part"
  wait $qemu
  echo "[n14] boot $boot: QEMU exit $?"
  grep -a "HELIX-IMMUNE\|HELIX-KERNEL: immune\|HELIX-KERNEL: law\|HELIX-KERNEL: PANIC\|panicked" "$serial" | sed "s/\r//; s/^/  /"
done
[ "$fail" = 0 ]
