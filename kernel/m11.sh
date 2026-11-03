#!/usr/bin/env bash
# Mejora 11 (docs/nucleo.md), C3: what is written is read back as it was last written, with the
# block cache in the file server. Runs inside the Hélix Live builder container, after the chains
# of kernel/m7.sh and kernel/m8.sh, with kernel/out at /out and the kernel folder at /k. It makes
# m11.img, a disk in helixfs version 2 that the file server writes (BusyBox and linux-check, as
# m7.img), and boots it once with the boot file m11.boot: the kernel tests only C3 there
# (tests_m11.rs), and linux-check writes /tmp/m11.txt three times, keeping it with fsync. Last,
# the host reads the image with code of its own (helixfs.py --check --tree): the disk has to be
# good, and /tmp/m11.txt what linux-check wrote last, "tres" 3000 times.
#   bash /k/m11.sh
set -uo pipefail
OUT=/out
PROGRAMS=$OUT/esp/HELIX/PROGRAMS
# The image lives in the container, as mejora 7's.
IMG=/tmp/m11.img
ESP=/tmp/esp-m11
fail=0
bad() {
  echo "[m11] $*"
  fail=1
}

python3 /k/helixfs.py "$IMG" --version 2 --free-mib 32 --file /usr/bin/busybox="$PROGRAMS/busybox" \
  --link /bin/sh=/usr/bin/busybox --file /usr/bin/linux-check="$PROGRAMS/linux-check" || exit 1
# A kernel without a seal (hito N11): this disk changes.
rm -rf "$ESP" && mkdir -p "$ESP/EFI/BOOT" "$ESP/HELIX/PROGRAMS" && cp "$OUT/unsealed/BOOTX64.EFI" "$ESP/EFI/BOOT/"
echo 1 > "$ESP/HELIX/PROGRAMS/m11.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m11.fd
# The disk is written: no readonly here.
timeout 900 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/tmp/vars-m11.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,file=$IMG \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/m11-serial.log -monitor none
code=$?
grep -a "HELIX-" "$OUT/m11-serial.log" | sed "s/\r//; s/^/  /"
echo "[m11] the boot of the written disk: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/m11-serial.log"; then
  bad "C3: the boot of the written disk did not pass"
fi

# What the host finds in the image after it.
rm -rf /tmp/m11tree && mkdir /tmp/m11tree
if ! python3 /k/helixfs.py --check "$IMG" --tree /tmp/m11tree > /tmp/m11check; then
  bad "C3: the host says the image is not good: $(cat /tmp/m11check)"
fi
sed "s/^/  [host] /" /tmp/m11check
yes tres | head -n 3000 > /tmp/m11-last
if [ -f /tmp/m11tree/tmp/m11.txt ] && cmp -s /tmp/m11-last /tmp/m11tree/tmp/m11.txt; then
  echo "[m11] C3: the host finds in /tmp/m11.txt what linux-check wrote last, \"tres\" 3000 times ($(wc -c < /tmp/m11-last) bytes)"
else
  bad "C3: the host does not find in /tmp/m11.txt what linux-check wrote last ($(wc -c < /tmp/m11tree/tmp/m11.txt 2> /dev/null || echo no) bytes there)"
fi
cp "$IMG" "$OUT/m11.img"
[ "$fail" = 0 ]
