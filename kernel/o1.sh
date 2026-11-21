#!/usr/bin/env bash
# ampliacion.md, O1: GNOME's applications for real. GNOME's calculator and text editor (GTK 4 and
# libadwaita, Ubuntu's, unmodified, from kernel/apps/o1.txt) on helix-display with N13's desktop
# (helix-kiosk, ui/ and serve.py), the person's session bus (helix-session --bus: Ubuntu's
# dbus-daemon) and the clipboard, opened by serve.py, on Hélix and on Linux, with the same
# programs and the same input. Runs inside the Hélix Live builder container, with kernel/out at
# /out, the kernel folder at /k and the helix-os-work volume at /work, after the disk is made (it
# has the desktop's tree with O1's packages and the steps /usr/share/helix/o1-steps.sh).
#
# 1. Hélix: the sealed disk and kernel, with the boot file o1.boot (tests_o1.rs), 2 GiB, QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), its QMP, and its clock started at a fixed time.
#    o1.py sends each step's input when the boot says "O1 ready N", and takes a screenshot each
#    time it says "O1 shot N".
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/o1-init.sh,
#    with N13's tree (/out/n13-root, which has O1's packages too), O1's steps and helix-session,
#    the same memory and clock.
# 3. o1.py compares them (O1.1 to O1.4), and the Hélix boot's own checks have to pass.
#   bash /k/o1.sh                    (O1_HELIX_ONLY=1: Hélix's boot alone, for development;
#                                     O1_LINUX_ONLY=1: Linux's alone, compared with the last
#                                     Hélix boot's serial log and screenshots in /out)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-o1
BASE=2026-11-04T10:00:00
fail=0
bad() {
  echo "[o1] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
LIMIT=${O1_TIMEOUT:-7200}
MEMORY=${O1_MEMORY:-2048}

# 1. Hélix.
if [ "${O1_LINUX_ONLY:-0}" = 1 ]; then
  echo "[o1] Linux's boot alone (O1_LINUX_ONLY=1), against Hélix's last ($OUT/o1-serial.log)"
  for n in 1 2 3 4; do cp "$OUT/o1-helix-$n.ppm" "/tmp/o1-helix-$n.ppm" 2> /dev/null; done
  grep -aq "HELIX-KERNEL: PASS" "$OUT/o1-serial.log" || bad "Hélix's last boot did not pass"
else
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/o1.boot"
rm -f /tmp/qmp-o1h.sock /tmp/o1-helix-*.ppm "$OUT/o1-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m "$MEMORY" -no-reboot $(FIRMWARE o1h) \
  -rtc base="$BASE",clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/o1-serial.log -qmp unix:/tmp/qmp-o1h.sock,server=on,wait=off &
qemu=$!
python3 /k/o1.py inject /tmp/qmp-o1h.sock "$OUT/o1-serial.log" /tmp/o1-helix "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^O1" "$OUT/o1-serial.log" | grep -av "^O1-STDERR\|^O1-LOG" | sed "s/\r//; s/^/  /"
echo "[o1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/o1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
for n in 1 2 3 4; do cp "/tmp/o1-helix-$n.ppm" "$OUT/o1-helix-$n.ppm" 2> /dev/null; done
fi
if [ "${O1_HELIX_ONLY:-0}" = 1 ]; then
  echo "[o1] Hélix's boot alone (O1_HELIX_ONLY=1): not compared"
  exit 1
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
elif [ ! -x "$OUT/n13-root/usr/bin/gnome-calculator" ] || [ ! -x "$OUT/n13-root/usr/bin/dbus-daemon" ]; then
  bad "N13's tree has no gnome-calculator or no dbus-daemon (kernel/apps/o1.txt): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  # N13's tree, and what O1 adds to the disk: its steps and helix-session (for the bus).
  rm -rf /tmp/o1-root && cp -a "$OUT/n13-root" /tmp/o1-root || exit 1
  install -D -m 0644 /k/o1-steps.sh /tmp/o1-root/usr/share/helix/o1-steps.sh
  install -D -m 0755 "$OUT/helix-session" /tmp/o1-root/usr/bin/helix-session
  # What comes from /out through Windows' folder may come without its x (papercuts, 2026-11-15:
  # "No working init found"): the programs of Hélix's own in the tree, executable.
  chmod 0755 /tmp/o1-root/usr/bin/busybox /tmp/o1-root/usr/bin/linux-check /tmp/o1-root/usr/bin/helix-display
  python3 /k/n13.py cpio /tmp/o1-root /k/o1-init.sh /tmp/virtio_input.ko.zst /tmp/o1.cpio || exit 1
  # Compressed, as kernel/n13.sh does: uncompressed it does not fit in its memory.
  gzip -1 -f /tmp/o1.cpio && mv /tmp/o1.cpio.gz /tmp/o1.cpio
  rm -f /tmp/qmp-o1l.sock /tmp/o1-linux-*.ppm "$OUT/o1-linux.log"
  # As kernel/n12.sh boots it: without SMAP, the framebuffer console not deferred and no cursor.
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m "$MEMORY" -no-reboot $(FIRMWARE o1l) \
    -rtc base="$BASE",clock=vm \
    -kernel "$KERNEL" -initrd /tmp/o1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/o1-linux.log -qmp unix:/tmp/qmp-o1l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/o1.py inject /tmp/qmp-o1l.sock "$OUT/o1-linux.log" /tmp/o1-linux "$LIMIT"
  wait $qemu
  grep -a "HELIX-O1-LINUX\|^O1" "$OUT/o1-linux.log" | grep -av "^O1-STDERR\|^O1-LOG" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-O1-LINUX: done" "$OUT/o1-linux.log" || bad "Linux's boot did not end its steps"
  for n in 1 2 3 4; do cp "/tmp/o1-linux-$n.ppm" "$OUT/o1-linux-$n.ppm" 2> /dev/null; done

  # 3. The same on both.
  python3 /k/o1.py compare "$OUT/o1-serial.log" "$OUT/o1-linux.log" /tmp/o1-helix /tmp/o1-linux || bad "O1.1, O1.2, O1.3 or O1.4: not met"
fi
[ "$fail" = 0 ]
