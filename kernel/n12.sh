#!/usr/bin/env bash
# Hito N12 (docs/nucleo.md): the screen, the keyboard and the mouse, and Hélix's own Wayland
# server, on Hélix and on Linux, with the same server and programs. Runs inside the Hélix Live
# builder container, with kernel/out at /out, the kernel folder at /k and the helix-os-work
# volume at /work, after the disk is made (it has helix-display, wev and weston-simple-shm).
#
# 1. Hélix: the sealed disk and kernel, with the boot file n12.boot (tests_n12.rs), QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), and its QMP. When the boot says "N12 ready",
#    n12.py sends the input, takes the screenshot and sends F12.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, so that its simpledrm
#    takes the same framebuffer of the firmware; its init is kernel/n12-init.sh, with the same
#    files (/out/n12-root) and the module virtio_input. The same input, the same screenshot.
# 3. n12.py compares them (Q1, Q2), and the Hélix boot's own checks (Q2 to Q4) have to pass.
#   bash /k/n12.sh
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n12
fail=0
bad() {
  echo "[n12] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/n12.boot"
rm -f /tmp/qmp-n12h.sock /tmp/n12-helix.ppm "$OUT/n12-serial.log"
# shellcheck disable=SC2046
timeout 1800 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE n12h) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/n12-serial.log -qmp unix:/tmp/qmp-n12h.sock,server=on,wait=off &
qemu=$!
python3 /k/n12.py inject /tmp/qmp-n12h.sock "$OUT/n12-serial.log" /tmp/n12-helix.ppm 1700
wait $qemu
code=$?
grep -a "HELIX-\|^N12" "$OUT/n12-serial.log" | sed "s/\r//; s/^/  /"
echo "[n12] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/n12-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  python3 /k/n12.py cpio "$OUT/n12-root" /k/n12-init.sh /tmp/virtio_input.ko.zst /tmp/n12.cpio || exit 1
  rm -f /tmp/qmp-n12l.sock /tmp/n12-linux.ppm "$OUT/n12-linux.log"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10). With fbcon=nodefer: Ubuntu's
  # kernel leaves the framebuffer console for when something is written to it, and until it
  # takes the framebuffer nobody sets its mode, so what is written to /dev/fb0 does not reach
  # the screen. Its cursor is off: the server stops the console (KD_GRAPHICS) only when it starts.
  # shellcheck disable=SC2046
  timeout 1800 qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE n12l) \
    -kernel "$KERNEL" -initrd /tmp/n12.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/n12-linux.log -qmp unix:/tmp/qmp-n12l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n12.py inject /tmp/qmp-n12l.sock "$OUT/n12-linux.log" /tmp/n12-linux.ppm 1700
  wait $qemu
  grep -a "HELIX-N12-LINUX\|^N12\|modulo" "$OUT/n12-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-N12-LINUX: done" "$OUT/n12-linux.log" || bad "Linux's boot did not end its steps"

  # 3. The same on both.
  python3 /k/n12.py compare "$OUT/n12-serial.log" "$OUT/n12-linux.log" /tmp/n12-helix.ppm /tmp/n12-linux.ppm || bad "Q1 or Q2: not the same as Linux"
  grep -a "^N12-MEASURED" "$OUT/n12-serial.log" | sed "s/\r//; s/^/  [n12] Q6, Hélix: /"
  grep -a "^N12-MEASURED" "$OUT/n12-linux.log" | sed "s/\r//; s/^/  [n12] Q6, Linux: /"
fi
cp /tmp/n12-helix.ppm "$OUT/n12-helix.ppm" 2> /dev/null
cp /tmp/n12-linux.ppm "$OUT/n12-linux.ppm" 2> /dev/null
[ "$fail" = 0 ]
