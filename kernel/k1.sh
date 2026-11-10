#!/usr/bin/env bash
# ampliacion.md, K1: helix-term, a terminal on the screen, on Hélix. Runs inside the Hélix Live
# builder container, with kernel/out at /out and the kernel folder at /k, after the disk is made:
# the sealed disk and kernel, with the boot file k1.boot (tests_k1.rs), QEMU's virtio keyboard
# (kbd0), the screen and its QMP. When the boot says so, k1.py types on the terminal and reads
# the screen; its checks and the boot's own have to pass.
#   bash /k/k1.sh                     (K1_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-k1
LIMIT=${K1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[k1] $*"
  fail=1
}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/k1.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-k1.fd
rm -f /tmp/qmp-k1.sock "$OUT/k1-serial.log" "$OUT"/k1-*.ppm
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-k1.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/k1-serial.log -qmp unix:/tmp/qmp-k1.sock,server=on,wait=off &
qemu=$!
python3 /k/k1.py person /tmp/qmp-k1.sock "$OUT/k1-serial.log" "$OUT" "$LIMIT" || bad "the screen did not show what was typed"
wait $qemu
code=$?
grep -a "HELIX-" "$OUT/k1-serial.log" | sed "s/\r//; s/^/  /"
echo "[k1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/k1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
[ "$fail" = 0 ]
