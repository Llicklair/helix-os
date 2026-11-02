#!/usr/bin/env bash
# Hito N11 (docs/nucleo.md): the boots of disks the host changed. Runs inside the Hélix Live
# builder container, after the normal boots of kernel/run.sh, with kernel/out at /out and the
# kernel folder at /k. From the sealed disk (/out/disk.img) it makes two copies with
# helixfs.py --tamper: T1, a byte changed in the middle of /usr/bin/sort and one in
# /disk/etc/os-release, nothing else; T2, a byte changed in the middle of /usr/bin/sort and
# every SHA-256 above it made again. It boots each once, with the sealed kernel and the boot
# file n11.boot saying which, and the kernel tests only that (N11.2 or N11.3). Last, the file
# server has to have said, in T2, that the disk does not match the seal.
#   bash /k/n11.sh
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n11
fail=0
bad() {
  echo "[n11] $*"
  fail=1
}

python3 /k/helixfs.py "$OUT/disk.img" --tamper /tmp/t1.img --path /usr/bin/sort --path /disk/etc/os-release || exit 1
python3 /k/helixfs.py "$OUT/disk.img" --tamper /tmp/t2.img --path /usr/bin/sort --rehash || exit 1
python3 /k/helixfs.py --check /tmp/t1.img | sed "s/^/  [host] /"
python3 /k/helixfs.py --check /tmp/t2.img | sed "s/^/  [host] /"
for t in T1 T2; do
  img=/tmp/$(echo "$t" | tr T t).img
  rm -rf "$ESP" && mkdir -p "$ESP/EFI/BOOT" "$ESP/HELIX/PROGRAMS"
  cp "$OUT/esp/EFI/BOOT/BOOTX64.EFI" "$ESP/EFI/BOOT/"
  echo "$t" > "$ESP/HELIX/PROGRAMS/n11.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
  timeout 1800 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=/tmp/vars.fd \
    -drive format=raw,file=fat:rw:"$ESP" \
    -drive if=none,id=disk,format=raw,readonly=on,file="$img" \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:"$OUT/n11-serial-$t.log" -monitor none
  code=$?
  grep -a "HELIX-\|^fs:" "$OUT/n11-serial-$t.log" | sed "s/\r//; s/^/  /"
  echo "[n11] $t: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/n11-serial-$t.log"; then
    bad "$t did not pass"
  fi
done
if ! grep -aq "fs: this disk does not match the seal the kernel carries" "$OUT/n11-serial-T2.log"; then
  bad "T2: the file server did not say that the disk does not match the seal"
fi
[ "$fail" = 0 ] && echo "[n11] T1 and T2 passed"
exit $fail
