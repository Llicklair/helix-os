#!/usr/bin/env bash
# ampliacion.md, I1: the installer, on Hélix (Linux has nothing like it to compare). Runs inside the
# Hélix Live builder container, with kernel/out at /out and the kernel folder at /k, after the disk
# is made. It needs (kernel/run.sh): a copy of the loader on the ESP, HELIX/PROGRAMS/BOOTX64.EFI,
# and helix-install on the sealed disk, /usr/bin/helix-install.
#
# 1. Boot 1, the medium: the ESP (i1.boot = 1), the sealed disk, a data volume (home.img) and a
#    third virtio-blk, empty, of 2 GiB (serial helix-destino); QEMU's virtio keyboard (kbd0), and
#    i1.py plays the person by QMP. helix-install proposes `install 2`, the person rejects it, and
#    the disk's SHA-256 has to be the same (I1.1); it proposes again, the person approves it, and it
#    installs (tests_i1.rs).
# 2. The host reads the disk with its own code (i1.py disk: the GPT and its CRC32s, the three
#    partitions by their types, the system's partition byte for byte disk.img, the data volume good
#    for helixfs.py with the person's home and accounts), and as the yardstick with sgdisk --verify,
#    fsck.fat -n and mtools (the loader byte for byte): I1.2.
# 3. Boot 2, the installed disk alone, with no medium: i1.sh adds i1.boot (= 2) to its ESP with
#    mcopy, the only change to it. The kernel finds the volumes by their types, the seal holds, the
#    person's home is theirs and 0700 and the person enters (U2's accounts); then the system starts,
#    and a minute later i1.py takes a screenshot of it (/out/i1-screen.ppm): the login screen with
#    the person, judged as L1 judges it (I1.3).
# The sealed disk has to be the same after both boots.
#   bash /k/i1.sh                     (I1_TIMEOUT: each boot cut at so many seconds, 3600)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-i1
HOME_IMG=/tmp/i1-home.img
TARGET=/tmp/i1-target.img
PARTS=/tmp/i1-parts
LIMIT=${I1_TIMEOUT:-3600}
export MTOOLS_SKIP_CHECK=1
fail=0
bad() {
  echo "[i1] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
show() {
  grep -a "HELIX-KERNEL: I1\|HELIX-I1\|HELIX-PERSON\|HELIX-KERNEL: disk\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL\|PANIC" "$1" |
    sed "s/\r//; s/^/  /"
}
[ -f "$OUT/esp/HELIX/PROGRAMS/BOOTX64.EFI" ] || bad "the ESP has no copy of the loader at HELIX/PROGRAMS/BOOTX64.EFI (kernel/run.sh puts it there)"
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 || exit 1
rm -f "$TARGET" && truncate -s 2G "$TARGET" || exit 1
sealed_before=$(sha256sum < "$OUT/disk.img")

# 1. Boot 1, the medium.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/i1.boot"
rm -f /tmp/qmp-i1.sock "$OUT/i1-serial-1.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE i1a) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -drive if=none,id=home,format=raw,file=$HOME_IMG \
  -device virtio-blk-pci,drive=home,disable-legacy=on \
  -drive if=none,id=target,format=raw,file=$TARGET \
  -device virtio-blk-pci,drive=target,disable-legacy=on,serial=helix-destino \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/i1-serial-1.log -qmp unix:/tmp/qmp-i1.sock,server=on,wait=off &
qemu=$!
python3 /k/i1.py person /tmp/qmp-i1.sock "$OUT/i1-serial-1.log" "$TARGET" "$LIMIT" ||
  bad "boot 1: the person could not do their part, or the disk changed while nobody had approved (I1.1)"
wait $qemu
code=$?
show "$OUT/i1-serial-1.log"
echo "[i1] Hélix's boot 1: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/i1-serial-1.log"; then
  bad "Hélix's boot 1 did not pass"
fi

# 2. The disk, read by the host (I1.2).
rm -rf "$PARTS"
python3 /k/i1.py disk "$TARGET" "$OUT/disk.img" "$OUT/esp/EFI/BOOT/BOOTX64.EFI" marcos 1002 "$PARTS" ||
  bad "I1.2: the host does not find the installed disk good"
if sgdisk --verify "$TARGET" > /tmp/i1-sgdisk.txt 2>&1 && grep -q "No problems found" /tmp/i1-sgdisk.txt; then
  echo "[i1] sgdisk --verify: no problems found"
else
  bad "I1.2: sgdisk --verify: $(tr '\n' ' ' < /tmp/i1-sgdisk.txt)"
fi
fsck.fat -n "$PARTS/esp.img" > /tmp/i1-fsck.txt 2>&1 && echo "[i1] fsck.fat -n: the ESP is good" ||
  bad "I1.2: fsck.fat -n: $(tr '\n' ' ' < /tmp/i1-fsck.txt)"
if mcopy -n -i "$PARTS/esp.img" ::/EFI/BOOT/BOOTX64.EFI /tmp/i1-loader.efi &&
  cmp -s /tmp/i1-loader.efi "$OUT/esp/EFI/BOOT/BOOTX64.EFI"; then
  echo "[i1] mtools: \\EFI\\BOOT\\BOOTX64.EFI is the medium's loader, byte for byte"
else
  bad "I1.2: the ESP's loader is not the medium's"
fi
python3 /k/helixfs.py --check "$PARTS/data.img" | sed "s/^/  [host] /"

# 3. Boot 2, the installed disk alone.
echo 2 > /tmp/i1.boot
mcopy -o -i "$TARGET@@1048576" /tmp/i1.boot ::/HELIX/PROGRAMS/i1.boot || bad "cannot add i1.boot to the installed ESP"
rm -f /tmp/qmp-i1.sock "$OUT/i1-serial-2.log" "$OUT/i1-screen.ppm"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE i1b) \
  -drive if=none,id=target,format=raw,file=$TARGET \
  -device virtio-blk-pci,drive=target,disable-legacy=on,serial=helix-destino \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/i1-serial-2.log -qmp unix:/tmp/qmp-i1.sock,server=on,wait=off &
qemu=$!
python3 /k/i1.py person /tmp/qmp-i1.sock "$OUT/i1-serial-2.log" "$TARGET" "$LIMIT" || bad "boot 2 never said it was done"
wait $qemu
code=$?
show "$OUT/i1-serial-2.log"
echo "[i1] Hélix's boot 2, from the installed disk alone: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/i1-serial-2.log"; then
  bad "Hélix's boot 2 did not pass"
fi
# The login screen with the person: as L1's own test judges it, once L1 is here.
if [ -f /k/l1.py ] && [ -f "$OUT/i1-screen.ppm" ]; then
  python3 /k/l1.py persons "$OUT/i1-screen.ppm" Marcos || bad "I1.3: the login screen does not show the person"
else
  echo "[i1] I1.3, the login screen: $OUT/i1-screen.ppm, not judged here (it needs L1's check)"
fi
[ "$(sha256sum < "$OUT/disk.img")" = "$sealed_before" ] && echo "[i1] the sealed disk, the same after both boots" ||
  bad "the sealed disk changed"
[ "$fail" = 0 ]
