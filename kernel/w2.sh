#!/usr/bin/env bash
# ampliacion.md, W2: programs of Windows with windows. Wine 9.0's Wayland driver on helix-display,
# with serve.py opening the Notepad and our own window of Win32 (windows-check window) as Inicio
# opens them, on Hélix and on Linux, with the same Wine, the same prefix template and the same
# input. Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel folder
# at /k and the helix-os-work volume at /work, after the disk is made (it has Wine's tree with what
# its windows use, helix-wine and the template, kernel/w2-steps.sh at /usr/share/helix and the
# programs' .desktop files in /usr/share/applications).
#
# 1. Hélix: the sealed disk and kernel, with the boot file w2.boot (tests_w2.rs), 2 GiB, QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), its QMP, and its clock started at a fixed time.
#    w2.py takes a screenshot each time the boot says "W2 shot N", and sends the next input.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/w2-init.sh,
#    with N13's tree (/out/n13-root), Wine's tree as the disk has it (kernel/wine-tree.sh, made
#    again here), W2's steps and the .desktop files, the same memory and clock.
# 3. w2.py compares them (W2.1 to W2.3), and the Hélix boot's own checks have to pass.
#   bash /k/w2.sh                    (W2_HELIX_ONLY=1: Hélix's boot alone, for development)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-w2
BASE=2026-11-04T10:00:00
fail=0
bad() {
  echo "[w2] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
LIMIT=${W2_TIMEOUT:-7200}
SHOTS="1 2 3 4 5 6"

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/w2.boot"
rm -f /tmp/qmp-w2h.sock /tmp/w2-helix-*.ppm "$OUT/w2-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE w2h) \
  -rtc base="$BASE",clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/w2-serial.log -qmp unix:/tmp/qmp-w2h.sock,server=on,wait=off &
qemu=$!
python3 /k/w2.py inject /tmp/qmp-w2h.sock "$OUT/w2-serial.log" /tmp/w2-helix "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^W2" "$OUT/w2-serial.log" | grep -av "W2-STDERR" | sed "s/\r//; s/^/  /"
echo "[w2] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/w2-serial.log"; then
  bad "Hélix's boot did not pass"
fi
for n in $SHOTS; do cp "/tmp/w2-helix-$n.ppm" "$OUT/w2-helix-$n.ppm" 2> /dev/null; done
if [ "${W2_HELIX_ONLY:-0}" = 1 ]; then
  echo "[w2] Hélix's boot alone (W2_HELIX_ONLY=1): not compared"
  exit 1
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
elif [ ! -x "$OUT/n13-root/usr/bin/python3.12" ]; then
  bad "N13's tree is not in /out/n13-root (kernel/run.sh makes it): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  # N13's tree, Wine's (the same files the disk has), and what W2 adds to the disk: its steps and
  # the programs' .desktop files (C1's and X1's too, as on the disk: Inicio lists the same).
  rm -rf /tmp/w2-root && cp -a "$OUT/n13-root" /tmp/w2-root || exit 1
  bash /k/wine-tree.sh "$OUT" /tmp/w2-wine > /dev/null || exit 1
  tar -C /tmp/w2-wine -cf - . | tar -C /tmp/w2-root -xf - --keep-directory-symlink || exit 1
  install -D -m 0644 /k/w2-steps.sh /tmp/w2-root/usr/share/helix/w2-steps.sh
  mkdir -p /tmp/w2-root/usr/share/applications
  cp /k/c1-applications/*.desktop /k/x1-applications/*.desktop /k/w2-applications/*.desktop /tmp/w2-root/usr/share/applications/
  # What no step uses, for the memory (2 GiB, the archive and its files): the desktop's WebKit
  # and Mesa (there is no kiosk here).
  rm -rf /tmp/w2-root/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so* /tmp/w2-root/usr/lib/x86_64-linux-gnu/libjavascriptcoregtk-4.1.so* \
    /tmp/w2-root/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1 /tmp/w2-root/usr/lib/x86_64-linux-gnu/libLLVM* \
    /tmp/w2-root/usr/lib/x86_64-linux-gnu/dri /tmp/w2-root/usr/lib/x86_64-linux-gnu/libgallium*
  # Docker Desktop's shared folder gives the copies of /out 0644 (papercuts, 2026-11-15).
  chmod 755 /tmp/w2-root/usr/bin/busybox /tmp/w2-root/usr/bin/linux-check /tmp/w2-root/usr/bin/helix-display \
    /tmp/w2-root/usr/bin/helix-wine 2> /dev/null
  python3 /k/n13.py cpio /tmp/w2-root /k/w2-init.sh /tmp/virtio_input.ko.zst /tmp/w2.cpio || exit 1
  gzip -1 -f /tmp/w2.cpio && mv /tmp/w2.cpio.gz /tmp/w2.cpio
  rm -f /tmp/qmp-w2l.sock /tmp/w2-linux-*.ppm "$OUT/w2-linux.log"
  # As kernel/n12.sh boots it: without SMAP, the framebuffer console not deferred and no cursor.
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE w2l) \
    -rtc base="$BASE",clock=vm \
    -kernel "$KERNEL" -initrd /tmp/w2.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/w2-linux.log -qmp unix:/tmp/qmp-w2l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/w2.py inject /tmp/qmp-w2l.sock "$OUT/w2-linux.log" /tmp/w2-linux "$LIMIT"
  wait $qemu
  grep -a "HELIX-W2-LINUX\|^W2" "$OUT/w2-linux.log" | grep -av "W2-STDERR" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-W2-LINUX: done" "$OUT/w2-linux.log" || bad "Linux's boot did not end its steps"
  for n in $SHOTS; do cp "/tmp/w2-linux-$n.ppm" "$OUT/w2-linux-$n.ppm" 2> /dev/null; done

  # 3. The same on both.
  python3 /k/w2.py compare "$OUT/w2-serial.log" "$OUT/w2-linux.log" /tmp/w2-helix /tmp/w2-linux || bad "W2.1, W2.2 or W2.3: not met"
fi
[ "$fail" = 0 ]
