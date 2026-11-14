#!/usr/bin/env bash
# Hito N13 (docs/nucleo.md): Hélix's desktop, ui/ and its server in Ubuntu's WebKit and Python on
# helix-display, on Hélix and on Linux, with the same programs and the same input. Runs inside
# the Hélix Live builder container, with kernel/out at /out, the kernel folder at /k and the
# helix-os-work volume at /work, after the disk is made (it has the desktop's tree).
#
# 1. Hélix: the sealed disk and kernel, with the boot file n13.boot (tests_n13.rs), 2 GiB, QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), its QMP, and its clock started at a fixed time.
#    n13.py takes a screenshot each time the boot says "N13 shot N", and sends E2's input.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init
#    kernel/n13-init.sh, with the same files (/out/n13-root), the same memory and clock.
# 3. n13.py compares them (E1, E2, E5, E6), and the Hélix boot's own checks (E4, E5) have to pass.
#   bash /k/n13.sh                    (N13_HELIX_ONLY=1: Hélix's boot alone, for development)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n13
BASE=2026-11-04T10:00:00
BASE_S=$(date -u -d "$BASE" +%s)
fail=0
bad() {
  echo "[n13] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
LIMIT=${N13_TIMEOUT:-7200}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/n13.boot"
rm -f /tmp/qmp-n13h.sock /tmp/n13-helix-*.ppm "$OUT/n13-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE n13h) \
  -rtc base="$BASE",clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/n13-serial.log -qmp unix:/tmp/qmp-n13h.sock,server=on,wait=off &
qemu=$!
python3 /k/n13.py inject /tmp/qmp-n13h.sock "$OUT/n13-serial.log" /tmp/n13-helix "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^N13" "$OUT/n13-serial.log" | sed "s/\r//; s/^/  /"
echo "[n13] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/n13-serial.log"; then
  bad "Hélix's boot did not pass"
fi
for n in 1 2 3; do cp "/tmp/n13-helix-$n.ppm" "$OUT/n13-helix-$n.ppm" 2> /dev/null; done
if [ "${N13_HELIX_ONLY:-0}" = 1 ]; then
  echo "[n13] Hélix's boot alone (N13_HELIX_ONLY=1): not compared"
  exit 1
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  python3 /k/n13.py cpio "$OUT/n13-root" /k/n13-init.sh /tmp/virtio_input.ko.zst /tmp/n13.cpio || exit 1
  # Compressed (2026-11-14): with the 480 MiB archive as it is, Linux said "Initramfs unpacking
  # failed: write error", most likely the archive and its files unpacked beside it not fitting in
  # its 2 GiB. The files are the same.
  gzip -1 -f /tmp/n13.cpio && mv /tmp/n13.cpio.gz /tmp/n13.cpio
  rm -f /tmp/qmp-n13l.sock /tmp/n13-linux-*.ppm "$OUT/n13-linux.log"
  # As kernel/n12.sh boots it: without SMAP, the framebuffer console not deferred and no cursor.
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE n13l) \
    -rtc base="$BASE",clock=vm \
    -kernel "$KERNEL" -initrd /tmp/n13.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/n13-linux.log -qmp unix:/tmp/qmp-n13l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n13.py inject /tmp/qmp-n13l.sock "$OUT/n13-linux.log" /tmp/n13-linux "$LIMIT"
  wait $qemu
  grep -a "HELIX-N13-LINUX\|^N13" "$OUT/n13-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-N13-LINUX: done" "$OUT/n13-linux.log" || bad "Linux's boot did not end its steps"
  for n in 1 2 3; do cp "/tmp/n13-linux-$n.ppm" "$OUT/n13-linux-$n.ppm" 2> /dev/null; done

  # 3. The same on both.
  python3 /k/n13.py compare "$OUT/n13-serial.log" "$OUT/n13-linux.log" /tmp/n13-helix /tmp/n13-linux "$BASE_S" \
    || bad "E1, E2, E5 or E6: not met"
fi
[ "$fail" = 0 ]
