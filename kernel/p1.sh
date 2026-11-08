#!/usr/bin/env bash
# ampliacion.md, P1: the person's channel, on Hélix (Linux has nothing like it). Runs inside the
# Hélix Live builder container, with kernel/out at /out and the kernel folder at /k, after the
# disk is made: the sealed disk and kernel, with the boot file p1.boot (tests_p1.rs), QEMU's
# virtio keyboard (kbd0), the screen and its QMP. p1.py plays the person when the boot says so,
# and then checks the screenshots; the boot's own checks have to pass.
#   bash /k/p1.sh                     (P1_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-p1
LIMIT=${P1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[p1] $*"
  fail=1
}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/p1.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-p1.fd
rm -f /tmp/qmp-p1.sock "$OUT/p1-serial.log" "$OUT"/p1-*.ppm
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-p1.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/p1-serial.log -qmp unix:/tmp/qmp-p1.sock,server=on,wait=off &
qemu=$!
python3 /k/p1.py person /tmp/qmp-p1.sock "$OUT/p1-serial.log" "$OUT" "$LIMIT" || bad "the person could not do their part"
wait $qemu
code=$?
grep -a "HELIX-" "$OUT/p1-serial.log" | sed "s/\r//; s/^/  /"
echo "[p1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/p1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
python3 /k/p1.py screen "$OUT" || bad "the screen: the console was not shown, or what it covered did not come back"
[ "$fail" = 0 ]
