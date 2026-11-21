#!/usr/bin/env bash
# ampliacion.md, D8: USB sticks, on Hélix and on Linux, with the same sticks and the same steps.
# Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel folder at /k and
# the helix-os-work volume at /work, after the disk is made.
#
# 0. The sticks (kernel/d8-images.sh): FAT32 and exFAT images, each boot with its own copies.
# 1. Hélix: the sealed disk and kernel, with the boot file d8.boot (tests_d8.rs), QEMU's qemu-xhci
#    with the FAT32 stick plugged in (usb-storage), and its QMP. d8.py is the person: at "D8-swap"
#    the exFAT stick takes the FAT32 one's place; at "D8-pull" it is pulled out while a program
#    reads it; at "D8-again" it comes back.
# 2. The host checks the FAT32 stick Hélix wrote and ejected (D8.2): fsck.fat -n and mtools
#    (kernel/d8-check.sh), against what d8.py expected-write says it has.
# 3. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/d8-init.sh,
#    with BusyBox, linux-check, the steps and the modules of usb-storage, xHCI, nls_iso8859-1 and
#    exfat (out of linux-modules-extra, which kernel/run.sh downloads for ONLY=D8). The same sticks.
# 4. d8.py compares the lines "D8 ..." of both, and the Hélix boot's own checks have to pass.
#   bash /k/d8.sh                     (D8_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-d8
LIMIT=${D8_TIMEOUT:-1800}
SOUND_DEB=${SOUND_DEB:-linux-modules-extra-6.8.0-149-generic_6.8.0-149.149_amd64.deb}
fail=0
bad() {
  echo "[d8] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
# The controller with ports to spare (D5: with one free, QEMU plugs a hub of its own), both sticks
# as block nodes (not -drive: device_del would take the drive with it), and the FAT32 one plugged in.
DEVICES() {
  echo -device qemu-xhci,id=xhci,p2=8,p3=8 \
    -blockdev driver=file,filename=/tmp/d8-fat32-$1.img,node-name=fatfile -blockdev driver=raw,file=fatfile,node-name=fat32 \
    -blockdev driver=file,filename=/tmp/d8-exfat-$1.img,node-name=exfile -blockdev driver=raw,file=exfile,node-name=exfat \
    -device usb-storage,bus=xhci.0,drive=fat32,id=stick0,removable=on
}

# 0. The sticks.
bash /k/d8-images.sh || { echo "[d8] the sticks could not be made"; exit 1; }
for s in helix linux; do
  cp "$OUT/d8/d8-fat32.img" "/tmp/d8-fat32-$s.img" && cp "$OUT/d8/d8-exfat.img" "/tmp/d8-exfat-$s.img"
done

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/d8.boot"
rm -f /tmp/qmp-d8h.sock "$OUT/d8-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE d8h) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on $(DEVICES helix) \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/d8-serial.log -qmp unix:/tmp/qmp-d8h.sock,server=on,wait=off &
qemu=$!
python3 /k/d8.py inject /tmp/qmp-d8h.sock "$OUT/d8-serial.log" "$LIMIT" helix
wait $qemu
code=$?
grep -a "HELIX-\|^xhci\|xhci: \|fat: " "$OUT/d8-serial.log" | sed "s/\r//; s/^/  /"
echo "[d8] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/d8-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. D8.2 on the host: the FAT32 stick Hélix wrote and ejected.
python3 /k/d8.py expected-write > /tmp/d8-expected.txt
bash /k/d8-check.sh /tmp/d8-fat32-helix.img /tmp/d8-expected.txt || bad "D8.2: the stick Hélix wrote is not right"

# 3. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULES=$(ls -d /work/root/lib/modules/*/kernel 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULES" ] || [ ! -f "$OUT/sound/$SOUND_DEB" ]; then
  bad "no Linux kernel, modules or linux-modules-extra (bash os/os.sh, ONLY=D8 bash kernel/run.sh): not compared"
else
  rm -rf /tmp/d8-root /tmp/d8-mods && mkdir -p /tmp/d8-root/usr/bin /tmp/d8-root/usr/share/helix /tmp/d8-mods
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/d8-root/usr/bin/
  cp /k/d8-steps.sh /tmp/d8-root/usr/share/helix/
  dpkg-deb --fsys-tarfile "$OUT/sound/$SOUND_DEB" \
    | tar -xO "./lib/modules/$(basename "$(dirname "$MODULES")")/kernel/fs/exfat/exfat.ko.zst" > /tmp/d8-mods/exfat.ko.zst
  [ -s /tmp/d8-mods/exfat.ko.zst ] || bad "no exfat.ko in linux-modules-extra"
  mods=("$MODULES/drivers/usb/storage/usb-storage.ko.zst" "$MODULES/drivers/usb/host/xhci-pci-renesas.ko.zst"
    "$MODULES/drivers/usb/host/xhci-pci.ko.zst" "$MODULES/fs/nls/nls_iso8859-1.ko.zst" /tmp/d8-mods/exfat.ko.zst)
  python3 /k/d8.py cpio /tmp/d8-root /k/d8-init.sh /tmp/d8.cpio "${mods[@]}" || exit 1
  rm -f /tmp/qmp-d8l.sock "$OUT/d8-linux.log"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE d8l) \
    -kernel "$KERNEL" -initrd /tmp/d8.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" $(DEVICES linux) \
    -display none -vga std -serial file:$OUT/d8-linux.log -qmp unix:/tmp/qmp-d8l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/d8.py inject /tmp/qmp-d8l.sock "$OUT/d8-linux.log" "$LIMIT" linux
  wait $qemu
  grep -a "HELIX-D8-LINUX\|modulo\|^D8 linux" "$OUT/d8-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-D8-LINUX: done" "$OUT/d8-linux.log" || bad "Linux's boot did not end its steps"

  # 4. The same on both.
  python3 /k/d8.py compare "$OUT/d8-serial.log" "$OUT/d8-linux.log" || bad "not the same as Linux"
fi
grep -a "^D8 helix dd\|D8 helix dd" "$OUT/d8-serial.log" | sed "s/\r//; s/^/  [D8.5] Hélix: /"
grep -a "^D8 linux dd" "$OUT/d8-linux.log" 2> /dev/null | sed "s/\r//; s/^/  [D8.5] Linux: /"
[ "$fail" = 0 ]
