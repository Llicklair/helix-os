#!/usr/bin/env bash
# docs/nucleo.md, N14.7: «Instalar Hélix» from the person's session, and the disk it installs
# booting alone. Runs inside the Hélix Live builder container, with kernel/out at /out and the
# kernel folder at /k, after `IMAGE=1 bash kernel/run.sh` made out/helix.img (N14.1).
#
# 1. Boot 1: the image a person boots, alone as in N14.1, and a second disk, empty, of 2 GiB
#    (serial helix-destino). n147.py plays the person: marta makes her account at the greeter
#    (N14.2), opens «Instalar Hélix», gives it the empty disk and nuria's name and password, and
#    approves it at her console (Ctrl+Alt+H, A: P1, R3). Then «Apagar» from the start menu.
# 2. The host reads the installed disk, with no boot of its own: helix-install --check (the
#    partitions, the loader and the system's image byte for byte) and i1.py's own code (the GPT and
#    its CRC32s, the three partitions by their types, the data volume with nuria's home, 0700), with
#    sgdisk --verify and fsck.fat -n as yardsticks. Its boot partition carries the loader, each
#    slot's kernel (N19) and system.boot, and no test file.
# 3. Boot 2: the installed disk alone, with helix.img gone. The login screen comes up with nuria,
#    she enters with her password, and this first boot learns and keeps what it learned (N14.3).
#   bash /k/n147.sh                   (N147_TIMEOUT: each boot cut at so many seconds, 5400)
set -uo pipefail
OUT=/out
IMG=/tmp/n147.img
TARGET=/tmp/n147-target.img
PARTS=/tmp/n147-parts
LIMIT=${N147_TIMEOUT:-5400}
LOADER=$OUT/esp/EFI/BOOT/BOOTX64.EFI
export MTOOLS_SKIP_CHECK=1
fail=0
bad() {
  echo "[n147] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
show() {
  grep -a "HELIX-KERNEL: I1\|HELIX-PERSON\|HELIX-IMMUNE\|HELIX-KERNEL: accounts\|PANIC" "$1" |
    sed "s/\r//; s/^/  /"
}
[ -f "$OUT/helix.img" ] || { echo "[n147] no out/helix.img: IMAGE=1 bash kernel/run.sh makes it"; exit 1; }
mkdir -p "$OUT/n147"
rm -f "$OUT"/n147/*.ppm
cp "$OUT/helix.img" "$IMG" || exit 1
rm -f "$TARGET" && truncate -s 2G "$TARGET" || exit 1
echo "[n147] the image a person boots: SHA-256 $(sha256sum < "$OUT/helix.img" | cut -d" " -f1)"

# 1. Boot 1: the image, and the empty disk beside it.
serial=$OUT/n147-serial-1.log
rm -f /tmp/qmp-n147.sock "$serial"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE n147a) \
  -drive if=none,id=disk,format=raw,file=$IMG \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -drive if=none,id=target,format=raw,file=$TARGET \
  -device virtio-blk-pci,drive=target,disable-legacy=on,serial=helix-destino \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$serial -qmp unix:/tmp/qmp-n147.sock,server=on,wait=off &
qemu=$!
python3 /k/n147.py install /tmp/qmp-n147.sock "$serial" "$OUT/n147" "$TARGET" "$LIMIT" ||
  bad "boot 1: the person could not install Hélix from her desktop"
wait $qemu
echo "[n147] boot 1: QEMU exit $?"
show "$serial"

# 2. The installed disk, read by the host.
"$OUT/helix-install" --check "$TARGET" --system-image "$OUT/disk.img" --loader "$LOADER" > /tmp/n147-check.txt 2>&1 ||
  bad "helix-install --check does not find the installed disk good"
sed "s/^/  [host] /" /tmp/n147-check.txt
files=$(grep -a "^I1 check: ESP file " /tmp/n147-check.txt | awk '{print $5}' | sort | tr '\n' ' ')
# N19: and each slot's kernel (A's, the running system's; B's, empty until an update).
[ "$files" = "EFI/BOOT/BOOTX64.EFI HELIX/A/KERNEL HELIX/B/KERNEL HELIX/PROGRAMS/system.boot " ] ||
  bad "N14.7: the installed boot partition has $files, and it should carry the loader, the slots' kernels and system.boot only"
rm -rf "$PARTS"
python3 /k/i1.py disk "$TARGET" "$OUT/disk.img" "$LOADER" nuria 1001 "$PARTS" ||
  bad "N14.7: the host does not find the installed disk good"
if sgdisk --verify "$TARGET" > /tmp/n147-sgdisk.txt 2>&1 && grep -q "No problems found" /tmp/n147-sgdisk.txt; then
  echo "[n147] sgdisk --verify: no problems found"
else
  bad "sgdisk --verify: $(tr '\n' ' ' < /tmp/n147-sgdisk.txt)"
fi
fsck.fat -n "$PARTS/esp.img" > /tmp/n147-fsck.txt 2>&1 && echo "[n147] fsck.fat -n: the boot partition is good" ||
  bad "fsck.fat -n: $(tr '\n' ' ' < /tmp/n147-fsck.txt)"
python3 /k/helixfs.py --check "$PARTS/data.img" | sed "s/^/  [host] /"

# 3. Boot 2: the installed disk alone, with helix.img gone.
rm -f "$IMG"
serial=$OUT/n147-serial-2.log
rm -f /tmp/qmp-n147.sock "$serial"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE n147b) \
  -drive if=none,id=target,format=raw,file=$TARGET \
  -device virtio-blk-pci,drive=target,disable-legacy=on,serial=helix-destino \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$serial -qmp unix:/tmp/qmp-n147.sock,server=on,wait=off &
qemu=$!
python3 /k/n147.py booted /tmp/qmp-n147.sock "$serial" "$OUT/n147" "$LIMIT" ||
  bad "boot 2: the installed disk did not come up with its person"
wait $qemu
echo "[n147] boot 2, the installed disk alone: QEMU exit $?"
show "$serial"
[ "$fail" = 0 ]
