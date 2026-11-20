#!/usr/bin/env bash
# Not a test: the Linux side of kernel/wakes.sh (development, lost wakeups): Ubuntu's 6.8, booted
# with OVMF as N13's Linux is, with N13's tree and the desktop of kernel/desktop.sh started by its
# init (kernel/wakes-init.sh), the same memory, devices and input (kernel/wakes.py). Runs inside
# the Hélix Live builder container, with kernel/out at /out, the kernel folder at /k and the
# helix-os-work volume at /work, after the disk is made.
set -uo pipefail
OUT=/out
LIMIT=${WAKES_TIMEOUT:-3600}
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  echo "[wakes] no Linux kernel or virtio_input in the helix-os-work volume"
  exit 1
fi
cp "$MODULE" /tmp/virtio_input.ko.zst
rm -rf /tmp/wakes-root && cp -a "$OUT/n13-root" /tmp/wakes-root || exit 1
install -D -m 0644 /k/desktop.sh /tmp/wakes-root/usr/share/helix/desktop.sh
# What came from /out (a folder of Windows, through Docker Desktop) may have lost its x bit.
chmod 755 /tmp/wakes-root/usr/bin/busybox /tmp/wakes-root/usr/bin/linux-check /tmp/wakes-root/usr/bin/helix-display \
  /tmp/wakes-root/usr/bin/helix-kiosk 2> /dev/null
python3 /k/n13.py cpio /tmp/wakes-root /k/wakes-init.sh /tmp/virtio_input.ko.zst /tmp/wakes.cpio || exit 1
gzip -1 -f /tmp/wakes.cpio && mv /tmp/wakes.cpio.gz /tmp/wakes.cpio
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-wakesl.fd
rm -f /tmp/qmp-wakesl.sock /tmp/wakes-linux-*.ppm "$OUT/wakes-linux.log"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-wakesl.fd \
  -rtc base=2026-11-04T10:00:00,clock=vm \
  -kernel "$KERNEL" -initrd /tmp/wakes.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
  -display none -vga std -serial file:$OUT/wakes-linux.log -qmp unix:/tmp/qmp-wakesl.sock,server=on,wait=off &
qemu=$!
python3 /k/wakes.py /tmp/qmp-wakesl.sock "$OUT/wakes-linux.log" /tmp/wakes-linux "$LIMIT"
wait $qemu
echo "[wakes] Linux: QEMU exit $?"
for n in 0 1 2 3 4 5 6 7; do cp "/tmp/wakes-linux-$n.ppm" "$OUT/wakes-linux-$n.ppm" 2> /dev/null; done
