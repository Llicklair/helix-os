#!/usr/bin/env bash
# ampliacion.md, the second batch: one order on Hélix and on Linux, and the lines it writes that
# start with the piece's name, the same on both. Runs inside the Hélix Live builder container,
# with kernel/out at /out, the kernel folder at /k and the helix-os-work volume at /work, after
# the disk is made.
#
# 1. Hélix: the sealed disk and kernel, with the boot file both.boot (tests_both.rs) holding the
#    order, which the kernel runs with BusyBox's sh.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, with BusyBox and
#    linux-check in its initramfs; its init runs the same order.
# 3. both.py compares the lines; the Hélix boot's own check has to pass.
#   PIECE=G1 RUN="/usr/bin/linux-check grupos" bash /k/both.sh   (BOTH_TIMEOUT: each boot, 1800 s)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-both
LIMIT=${BOTH_TIMEOUT:-1800}
PIECE=${PIECE:?a piece, as G1}
RUN=${RUN:?an order, as /usr/bin/linux-check grupos}
fail=0
bad() {
  echo "[both] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
printf '%s\n' "$RUN" > "$ESP/HELIX/PROGRAMS/both.boot"
rm -f "$OUT/both-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE bothh) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/both-serial.log -monitor none
code=$?
grep -a "HELIX-" "$OUT/both-serial.log" | sed "s/\r//; s/^/  /"
echo "[both] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/both-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  bad "no Linux kernel in the helix-os-work volume (bash os/os.sh makes it): not compared"
else
  rm -rf /tmp/both-root && mkdir -p /tmp/both-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/both-root/usr/bin/
  {
    echo "#!/bin/sh"
    echo "export PATH=/usr/bin:/bin"
    echo "busybox mount -t devtmpfs dev /dev"
    echo "busybox mount -t proc proc /proc"
    echo "busybox mount -t sysfs sys /sys"
    echo "busybox mount -t tmpfs tmp /tmp"
    # Y1: the pseudo-terminals, as a Linux system mounts them.
    echo "busybox mkdir -p /dev/pts"
    echo "busybox mount -t devpts devpts /dev/pts"
    echo "$RUN"
    echo "echo HELIX-BOTH-LINUX: done"
    echo "busybox poweroff -f"
  } > /tmp/both-init.sh
  python3 /k/d5.py cpio /tmp/both-root /tmp/both-init.sh /tmp/both.cpio || exit 1
  rm -f "$OUT/both-linux.log"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE bothl) \
    -kernel "$KERNEL" -initrd /tmp/both.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" \
    -display none -vga std -serial file:$OUT/both-linux.log -monitor none
  grep -aq "HELIX-BOTH-LINUX: done" "$OUT/both-linux.log" || bad "Linux's boot did not end its steps"
  python3 /k/both.py compare "$PIECE" "$OUT/both-serial.log" "$OUT/both-linux.log" || bad "not the same as Linux"
fi
[ "$fail" = 0 ]
