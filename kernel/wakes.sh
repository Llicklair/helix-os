#!/usr/bin/env bash
# Not a test: a boot for development that looks for wakeups the kernel loses (kernel/wakes.py,
# helix-kernel/src/wakes.rs). Hélix's desktop as hito N13 starts it (kernel/desktop.sh), with
# QEMU's virtio keyboard and tablet and its QMP; the kernel says on the serial port each Linux
# thread that waits for something that is already there, and the desktop's logs and the keys
# with its time. Runs inside the Hélix Live builder container, with kernel/out at /out and the
# kernel folder at /k, after the disk is made (kernel/run.sh with ONLY=WAKES).
#   bash /k/wakes.sh                  (WAKES_TIMEOUT: 3600 s)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-wakes
LIMIT=${WAKES_TIMEOUT:-3600}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/wakes.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-wakes.fd
rm -f /tmp/qmp-wakes.sock /tmp/wakes-*.ppm "$OUT/wakes-serial.log"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-wakes.fd \
  -rtc base=2026-11-04T10:00:00,clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/wakes-serial.log -qmp unix:/tmp/qmp-wakes.sock,server=on,wait=off &
qemu=$!
python3 /k/wakes.py /tmp/qmp-wakes.sock "$OUT/wakes-serial.log" /tmp/wakes "$LIMIT"
wait $qemu
echo "[wakes] QEMU exit $?"
for n in 0 1 2 3 4 5 6 7; do cp "/tmp/wakes-$n.ppm" "$OUT/wakes-$n.ppm" 2> /dev/null; done
grep -a "LOST" "$OUT/wakes-serial.log" | sed "s/\r//" | head -50
exit 1
