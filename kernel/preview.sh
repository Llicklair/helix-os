#!/usr/bin/env bash
# A look at Hélix, not a test: the system as it boots for a person, in QEMU, seen and typed on
# from a browser (kernel/preview.py). Runs inside the Hélix Live builder container, with
# kernel/out at /out and the kernel folder at /k, after the disk is made; kernel/run.sh with
# ONLY=PREVIEW gives the container the port 8080 of this machine only (127.0.0.1).
#
# The sealed disk, read-only; a data volume (V1) kept in kernel/out/preview-home.img across
# previews, made the first time with ana's home (/ana, hers and 0700); QEMU's virtio keyboard and
# the screen. The boot file preview.boot (helix-kernel/src/preview.rs) starts the system with
# helix-term and its login, and stays. It runs until the container is stopped.
#   bash /k/preview.sh                (PREVIEW_PORT: 8080; PREVIEW_MODE: system, console or desktop)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-preview
HOME_IMG=$OUT/preview-home.img
if [ ! -f "$HOME_IMG" ]; then
  python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
fi
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
# PREVIEW_MODE=system (the default): the system boot of B1, as an installed system boots, with its
# boot screen, the greeter and each person's session (system.boot). console: the system with
# helix-term and its login; desktop: Hélix's desktop alone (kernel/desktop.sh), as N13 runs it.
MODE=${PREVIEW_MODE:-system}
if [ "$MODE" = system ]; then
  echo system > "$ESP/HELIX/PROGRAMS/system.boot"
else
  echo "$MODE" > "$ESP/HELIX/PROGRAMS/preview.boot"
fi
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-preview.fd
rm -f /tmp/qmp-preview.sock "$OUT/preview-serial.log"
qemu-system-x86_64 -machine q35 -cpu max -m 2048 \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-preview.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -drive if=none,id=home,format=raw,file=$HOME_IMG \
  -device virtio-blk-pci,drive=home,disable-legacy=on \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0,id=net0,disable-legacy=on \
  -display none -vga std -serial file:$OUT/preview-serial.log -qmp unix:/tmp/qmp-preview.sock,server=on,wait=off &
qemu=$!
python3 /k/preview.py /tmp/qmp-preview.sock "$OUT/preview-serial.log" "${PREVIEW_PORT:-8080}" &
viewer=$!
wait $qemu
echo "[preview] the machine ended"
kill $viewer 2> /dev/null
