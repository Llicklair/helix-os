#!/usr/bin/env bash
# ampliacion.md, X1: programs of X11. helix-display with the desktop of N13 (helix-kiosk, ui/ and
# serve.py), and xterm and xeyes of Ubuntu opened by serve.py, each with its own Xwayland of
# Ubuntu (`helix-display x11`), and xev; on Hélix and on Linux, with the same programs and the
# same input. Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel
# folder at /k and the helix-os-work volume at /work, after the disk is made (it has the desktop's
# tree with X1's packages, kernel/apps/x1.txt, the steps /usr/share/helix/x1-steps.sh and
# helix-xeyes.desktop in /usr/share/applications).
#
# 1. Hélix: the sealed disk and kernel, with the boot file x1.boot (tests_x1.rs), 2 GiB, QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), its QMP, and its clock started at a fixed time.
#    x1.py takes a screenshot each time the boot says "X1 shot N", and sends the next input.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/x1-init.sh,
#    with N13's tree (/out/n13-root) and X1's steps and .desktop files, the same memory and clock.
# 3. x1.py compares them (X1.1 to X1.4), and the Hélix boot's own checks have to pass.
#   bash /k/x1.sh                    (X1_HELIX_ONLY=1: Hélix's boot alone, for development;
#                                     X1_LINUX_ONLY=1: Linux's alone, compared with the last Hélix
#                                     boot's serial log and screenshots in /out, for development)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-x1
BASE=2026-11-04T10:00:00
SHOTS="1 2 3 4 5 6"
fail=0
bad() {
  echo "[x1] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
LIMIT=${X1_TIMEOUT:-7200}

# 1. Hélix.
if [ "${X1_LINUX_ONLY:-0}" = 1 ]; then
  for n in $SHOTS; do cp "$OUT/x1-helix-$n.ppm" "/tmp/x1-helix-$n.ppm" 2> /dev/null; done
  echo "[x1] Linux's boot alone (X1_LINUX_ONLY=1): compared with the last Hélix boot's, in /out; it does not count"
  fail=1
else
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/x1.boot"
rm -f /tmp/qmp-x1h.sock /tmp/x1-helix-*.ppm "$OUT/x1-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE x1h) \
  -rtc base="$BASE",clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/x1-serial.log -qmp unix:/tmp/qmp-x1h.sock,server=on,wait=off &
qemu=$!
python3 /k/x1.py inject /tmp/qmp-x1h.sock "$OUT/x1-serial.log" /tmp/x1-helix "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^X1" "$OUT/x1-serial.log" | sed "s/\r//; s/^/  /"
echo "[x1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/x1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
for n in $SHOTS; do cp "/tmp/x1-helix-$n.ppm" "$OUT/x1-helix-$n.ppm" 2> /dev/null; done
if [ "${X1_HELIX_ONLY:-0}" = 1 ]; then
  echo "[x1] Hélix's boot alone (X1_HELIX_ONLY=1): not compared"
  exit 1
fi
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
elif [ ! -x "$OUT/n13-root/usr/bin/Xwayland" ] || [ ! -x "$OUT/n13-root/usr/bin/xterm" ]; then
  bad "N13's tree has no Xwayland or no xterm (kernel/apps/x1.txt, kernel/run.sh and n13-tree.sh add them): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  # N13's tree, and what X1 adds to the disk: its steps and its .desktop files.
  rm -rf /tmp/x1-root && cp -a "$OUT/n13-root" /tmp/x1-root || exit 1
  install -D -m 0644 /k/x1-steps.sh /tmp/x1-root/usr/share/helix/x1-steps.sh
  # What came through the folder Docker Desktop shares with Windows may have lost its execute bits
  # (the boot partition's BusyBox, /bin/sh): without them Linux finds no init (papercuts, 2026-11-15).
  chmod 755 /tmp/x1-root/usr/bin/busybox /tmp/x1-root/usr/bin/linux-check /tmp/x1-root/usr/bin/helix-display
  mkdir -p /tmp/x1-root/usr/share/applications && cp /k/x1-applications/*.desktop /tmp/x1-root/usr/share/applications/
  python3 /k/n13.py cpio /tmp/x1-root /k/x1-init.sh /tmp/virtio_input.ko.zst /tmp/x1.cpio || exit 1
  # Compressed, as kernel/n13.sh and c1.sh do: uncompressed, it does not fit in 2 GiB.
  gzip -1 -f /tmp/x1.cpio && mv /tmp/x1.cpio.gz /tmp/x1.cpio
  rm -f /tmp/qmp-x1l.sock /tmp/x1-linux-*.ppm "$OUT/x1-linux.log"
  # As kernel/n12.sh boots it: without SMAP, the framebuffer console not deferred and no cursor.
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE x1l) \
    -rtc base="$BASE",clock=vm \
    -kernel "$KERNEL" -initrd /tmp/x1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/x1-linux.log -qmp unix:/tmp/qmp-x1l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/x1.py inject /tmp/qmp-x1l.sock "$OUT/x1-linux.log" /tmp/x1-linux "$LIMIT"
  wait $qemu
  grep -a "HELIX-X1-LINUX\|^X1" "$OUT/x1-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-X1-LINUX: done" "$OUT/x1-linux.log" || bad "Linux's boot did not end its steps"
  for n in $SHOTS; do cp "/tmp/x1-linux-$n.ppm" "$OUT/x1-linux-$n.ppm" 2> /dev/null; done

  # 3. The same on both.
  python3 /k/x1.py compare "$OUT/x1-serial.log" "$OUT/x1-linux.log" /tmp/x1-helix /tmp/x1-linux || bad "X1.1 to X1.4: not met"
fi
[ "$fail" = 0 ]
