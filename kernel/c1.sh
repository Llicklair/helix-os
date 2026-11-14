#!/usr/bin/env bash
# ampliacion.md, C1: windows of programs. helix-display with the desktop of N13 (helix-kiosk, ui/
# and serve.py) and two programs of Ubuntu, wev and weston-simple-touch, opened by serve.py, on
# Hélix and on Linux, with the same programs and the same input. Runs inside the Hélix Live
# builder container, with kernel/out at /out, the kernel folder at /k and the helix-os-work volume
# at /work, after the disk is made (it has the desktop's tree, weston-simple-touch, the steps
# /usr/share/helix/c1-steps.sh and the programs' .desktop files in /usr/share/applications).
#
# 1. Hélix: the sealed disk and kernel, with the boot file c1.boot (tests_c1.rs), 2 GiB, QEMU's
#    virtio keyboard (kbd0) and tablet (tab0), its QMP, and its clock started at a fixed time.
#    c1.py takes a screenshot each time the boot says "C1 shot N", and sends the next input.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/c1-init.sh,
#    with N13's tree (/out/n13-root) and C1's steps and .desktop files, the same memory and clock.
# 3. c1.py compares them (C1.1 to C1.3), and the Hélix boot's own checks have to pass.
#   bash /k/c1.sh                    (C1_HELIX_ONLY=1: Hélix's boot alone, for development)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-c1
BASE=2026-11-04T10:00:00
fail=0
bad() {
  echo "[c1] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
LIMIT=${C1_TIMEOUT:-7200}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/c1.boot"
rm -f /tmp/qmp-c1h.sock /tmp/c1-helix-*.ppm "$OUT/c1-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE c1h) \
  -rtc base="$BASE",clock=vm \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/c1-serial.log -qmp unix:/tmp/qmp-c1h.sock,server=on,wait=off &
qemu=$!
python3 /k/c1.py inject /tmp/qmp-c1h.sock "$OUT/c1-serial.log" /tmp/c1-helix "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^C1" "$OUT/c1-serial.log" | sed "s/\r//; s/^/  /"
echo "[c1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/c1-serial.log"; then
  bad "Hélix's boot did not pass"
fi
for n in 1 2 3 4; do cp "/tmp/c1-helix-$n.ppm" "$OUT/c1-helix-$n.ppm" 2> /dev/null; done
if [ "${C1_HELIX_ONLY:-0}" = 1 ]; then
  echo "[c1] Hélix's boot alone (C1_HELIX_ONLY=1): not compared"
  exit 1
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
elif [ ! -x "$OUT/n13-root/usr/bin/weston-simple-touch" ] || [ ! -f "$OUT/n13-root/usr/share/helix/ui/windows.js" ]; then
  bad "N13's tree has no weston-simple-touch or no ui/windows.js (kernel/run.sh and n13-tree.sh add them): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  # N13's tree, and what C1 adds to the disk: its steps and the programs' .desktop files.
  rm -rf /tmp/c1-root && cp -a "$OUT/n13-root" /tmp/c1-root || exit 1
  install -D -m 0644 /k/c1-steps.sh /tmp/c1-root/usr/share/helix/c1-steps.sh
  mkdir -p /tmp/c1-root/usr/share/applications && cp /k/c1-applications/*.desktop /tmp/c1-root/usr/share/applications/
  python3 /k/n13.py cpio /tmp/c1-root /k/c1-init.sh /tmp/virtio_input.ko.zst /tmp/c1.cpio || exit 1
  # Compressed, as kernel/n13.sh does (2026-11-14): uncompressed, Linux said "Initramfs unpacking
  # failed: write error" (the archive and its files beside it do not fit in its 2 GiB).
  gzip -1 -f /tmp/c1.cpio && mv /tmp/c1.cpio.gz /tmp/c1.cpio
  rm -f /tmp/qmp-c1l.sock /tmp/c1-linux-*.ppm "$OUT/c1-linux.log"
  # As kernel/n12.sh boots it: without SMAP, the framebuffer console not deferred and no cursor.
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE c1l) \
    -rtc base="$BASE",clock=vm \
    -kernel "$KERNEL" -initrd /tmp/c1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/c1-linux.log -qmp unix:/tmp/qmp-c1l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/c1.py inject /tmp/qmp-c1l.sock "$OUT/c1-linux.log" /tmp/c1-linux "$LIMIT"
  wait $qemu
  grep -a "HELIX-C1-LINUX\|^C1" "$OUT/c1-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-C1-LINUX: done" "$OUT/c1-linux.log" || bad "Linux's boot did not end its steps"
  for n in 1 2 3 4; do cp "/tmp/c1-linux-$n.ppm" "$OUT/c1-linux-$n.ppm" 2> /dev/null; done

  # 3. The same on both.
  python3 /k/c1.py compare "$OUT/c1-serial.log" "$OUT/c1-linux.log" /tmp/c1-helix /tmp/c1-linux || bad "C1.1, C1.2 or C1.3: not met"
fi
[ "$fail" = 0 ]
