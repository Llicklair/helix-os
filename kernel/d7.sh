#!/usr/bin/env bash
# ampliacion.md, D7: the PS/2 keyboard of the PC's i8042 controller, on Hélix and on Linux, with
# the same keys. Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel
# folder at /k and the helix-os-work volume at /work, after the disk is made.
#
# 1. Hélix: the sealed disk and kernel, with the boot file d7.boot (tests_d7.rs), q35 with its
#    i8042 and nothing else to type on, and its QMP. When the boot says "D7 ready", d7.py sends
#    the keys, and F12 last. The driver's first line has to say that the port it asked for, not
#    its own, was refused (NO_RIGHT), and that the keyboard took the reset, set 2 and scanning.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/d7-init.sh,
#    with BusyBox and linux-check; its i8042 and atkbd are in its kernel. The same keys.
# 3. d7.py compares the lines "D7 ..." of both, and the Hélix boot's own checks have to pass.
#   bash /k/d7.sh                     (D7_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-d7
LIMIT=${D7_TIMEOUT:-1800}
fail=0
bad() {
  echo "[d7] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/d7.boot"
rm -f /tmp/qmp-d7h.sock "$OUT/d7-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE d7h) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/d7-serial.log -qmp unix:/tmp/qmp-d7h.sock,server=on,wait=off &
qemu=$!
python3 /k/d7.py inject /tmp/qmp-d7h.sock "$OUT/d7-serial.log" "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^i8042" "$OUT/d7-serial.log" | sed "s/\r//; s/^/  /"
echo "[d7] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/d7-serial.log"; then
  bad "Hélix's boot did not pass"
fi
grep -aq "HELIX-TASK i8042: i8042: ready: the keyboard reset yes, set 2 yes, scanning yes;.*port 0x70 asked: NO_RIGHT" "$OUT/d7-serial.log" ||
  bad "the driver did not prepare the keyboard, or a port not its own was not refused"

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  bad "no Linux kernel in the helix-os-work volume (bash os/os.sh makes it): not compared"
else
  rm -rf /tmp/d7-root && mkdir -p /tmp/d7-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/d7-root/usr/bin/
  python3 /k/d7.py cpio /tmp/d7-root /k/d7-init.sh /tmp/d7.cpio || exit 1
  rm -f /tmp/qmp-d7l.sock "$OUT/d7-linux.log"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE d7l) \
    -kernel "$KERNEL" -initrd /tmp/d7.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" \
    -display none -vga std -serial file:$OUT/d7-linux.log -qmp unix:/tmp/qmp-d7l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/d7.py inject /tmp/qmp-d7l.sock "$OUT/d7-linux.log" "$LIMIT"
  wait $qemu
  grep -a "HELIX-D7-LINUX" "$OUT/d7-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-D7-LINUX: done" "$OUT/d7-linux.log" || bad "Linux's boot did not end its steps"

  # 3. The same on both.
  python3 /k/d7.py compare "$OUT/d7-serial.log" "$OUT/d7-linux.log" || bad "not the same as Linux"
fi
[ "$fail" = 0 ]
