#!/usr/bin/env bash
# ampliacion.md, L1: entering from the desktop. Runs inside the Hélix Live builder container,
# with kernel/out at /out and the kernel folder at /k, after the disk is made (with helix-session,
# kernel/desktop.d and the greeter's files).
#
# One system boot (`system.boot`), with the test file l1.boot (tests_l1.rs), the sealed disk, a
# data volume with /ana (1001, 0700), QEMU's virtio keyboard (kbd0), the screen and its QMP. The
# boot says what the person does next ("HELIX-L1: <step>"), and l1.py does it by QMP: a wrong
# password, ana's, the first boot's assistant, locking and unlocking, logging out, and helix.
#   bash /k/l1.sh                     (L1_TIMEOUT: the boot cut at so many seconds, 7200)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-l1
HOME_IMG=/tmp/l1-home.img
LIMIT=${L1_TIMEOUT:-7200}
fail=0
bad() {
  echo "[l1] $*"
  fail=1
}
mkdir -p "$OUT/l1"
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo system > "$ESP/HELIX/PROGRAMS/system.boot"
echo 1 > "$ESP/HELIX/PROGRAMS/l1.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-l1.fd
rm -f /tmp/qmp-l1.sock "$OUT/l1-serial.log" "$OUT"/l1/*.ppm
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-l1.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -drive if=none,id=home,format=raw,file=$HOME_IMG \
  -device virtio-blk-pci,drive=home,disable-legacy=on \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/l1-serial.log -qmp unix:/tmp/qmp-l1.sock,server=on,wait=off &
qemu=$!
python3 /k/l1.py person /tmp/qmp-l1.sock "$OUT/l1-serial.log" "$OUT/l1" "$LIMIT" || bad "the person could not do their part"
wait $qemu
code=$?
grep -a "HELIX-KERNEL: L1\|HELIX-L1\|HELIX-BOOT\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/l1-serial.log" | sed "s/\r//; s/^/  /"
echo "[l1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/l1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
[ "$fail" = 0 ]
