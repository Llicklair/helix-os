#!/usr/bin/env bash
# Mejora 14 (docs/nucleo.md): the stick of the PC's boot, as kernel/real.sh writes it onto the
# real stick and kernel/m14.sh boots it in QEMU. Its three partitions (kernel/stick.py):
# - HELIX-BOOT, FAT: kernel/out/esp (the loader at EFI/BOOT/BOOTX64.EFI and the boot files), with
#   the boot files of this boot: stick.boot (the system's disk is the stick's) and real.boot
#   (what P1 to P6 ask; "fetch URL SHA256", what P6 downloads);
# - HELIX-DISK: kernel/out/disk.img, byte for byte;
# - HELIX-RESULTS: the results file (kernel/results-image.sh).
# Runs in the builder, with kernel/out at /out and the kernel folder at /k.
#   bash /k/real-stick.sh OUT.img "fetch URL SHA256" [STICK_BYTES]
# With the real stick's size, OUT.img ends with the last partition and OUT.img.tail is the
# GPT's backup, for the stick's last 33 blocks (kernel/stick.py --total).
set -euo pipefail
out=$1
fetch=$2
total=${3:-}
tmp=$(mktemp -d)
cp -r /out/esp "$tmp/esp"
rm -f "$tmp/esp/HELIX/PROGRAMS/only"
echo 1 > "$tmp/esp/HELIX/PROGRAMS/stick.boot"
echo "$fetch" > "$tmp/esp/HELIX/PROGRAMS/real.boot"
mib=$(($(du -sm "$tmp/esp" | cut -f1) + 16))
mkfs.vfat -C -n HELIX-BOOT "$tmp/esp.img" $((mib * 1024)) > /dev/null
MTOOLS_SKIP_CHECK=1 mcopy -s -i "$tmp/esp.img" "$tmp/esp/EFI" "$tmp/esp/HELIX" ::
bash /k/results-image.sh "$tmp/results.img" 16
python3 /k/stick.py "$out" --boot "$tmp/esp.img" --disk /out/disk.img --results "$tmp/results.img" ${total:+--total "$total"}
rm -rf "$tmp"
