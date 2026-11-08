#!/usr/bin/env bash
# ampliacion.md, E1: powering off and rebooting, on Hélix. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after the disk is made. Two boots
# of the sealed disk and kernel, with the boot file e1.boot (tests_e1.rs) saying poweroff, then
# reboot; QEMU runs with -no-reboot, and e1.py writes what QMP says of the machine. The first has
# to end by itself with QEMU exit 0 and SHUTDOWN guest-shutdown, the second with guest-reset; and
# each boot's first check has to pass.
#   bash /k/e1.sh                     (E1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-e1
LIMIT=${E1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[e1] $*"
  fail=1
}
for order in poweroff reboot; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$order" > "$ESP/HELIX/PROGRAMS/e1.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-e1.fd
  rm -f /tmp/qmp-e1.sock "$OUT/e1-$order.log" "$OUT/e1-$order-events.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-e1.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/e1-$order.log -qmp unix:/tmp/qmp-e1.sock,server=on,wait=off &
  qemu=$!
  python3 /k/e1.py watch /tmp/qmp-e1.sock "$OUT/e1-$order-events.log" &
  watcher=$!
  wait $qemu
  code=$?
  wait $watcher
  grep -a "HELIX-E1\|E1\.\|power:" "$OUT/e1-$order.log" | sed "s/\r//; s/^/  /"
  reason=$(grep -o '"reason": "[a-z-]*"' "$OUT/e1-$order-events.log" | head -1)
  want=guest-shutdown
  [ "$order" = reboot ] && want=guest-reset
  echo "[e1] $order: QEMU exit $code, QMP's SHUTDOWN $reason (wanted $want)"
  [ "$code" = 0 ] && echo "$reason" | grep -q "$want" || bad "$order: the machine did not go as it should"
  grep -aq "E1.1 who may: PASS" "$OUT/e1-$order.log" || bad "$order: E1.1 did not pass"
done
[ "$fail" = 0 ]
