#!/usr/bin/env bash
# ampliacion.md, D8: the two USB sticks of kernel/d8.sh, made with the tools of the development
# machine, for kernel/d8.sh and the host's tests of the `fat` server
# (kernel/helix-user/src/bin/fat/tests.rs). In a container of helix-os-builder (it has dosfstools and
# mtools), with kernel/out at /out and the kernel folder at /k:
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W)/kernel/out:/out" -v "$(pwd -W)/kernel:/k:ro" helix-os-builder bash /k/d8-images.sh
# Out, in /out/d8:
#   d8-fat32.img   96 MiB, mkfs.vfat -F 32 -n HELIXFAT, the files of `d8.py tree fat32` put by mtools
#                  (solo-lectura.txt with the read-only attribute), checked by fsck.fat -n
#   d8-exfat.img   64 MiB, mkfs.exfat -L Memoria, the files of `d8.py tree exfat` put by
#                  `d8.py exfat-fill` (with partido.bin in two pieces), checked by fsck.exfat -n
#   d8-exfat.list  d8.py listing of the files put in it (names, sizes, dates, SHA-256)
#   d8-fat32.list  only in a --privileged container: d8.py listing of the FAT32 one mounted by this
#                  machine's Linux (vfat, on a loop device), as kernel/d8-init.sh mounts it
#   *.sha256       each image's SHA-256
# exfatprogs (kernel/d8-tools.txt) is downloaded once, SHA-256 checked. Nothing here uses FUSE: a FUSE
# mount left without its daemon hangs every `sync` of the machine (papercuts.md, 2026-11-21).
set -euo pipefail
OUT=/out/d8
TOOLS=/tmp/d8-tools
mkdir -p "$OUT/debs" "$TOOLS"
grep -v '^#' /k/d8-tools.txt | grep . | while read -r sha pool; do
  file="$OUT/debs/$(basename "$pool")"
  [ -f "$file" ] || wget -q -O "$file" "http://archive.ubuntu.com/ubuntu/$pool" \
    || { rm -f "$file"; wget -q -O "$file" "https://launchpad.net/ubuntu/+archive/primary/+files/$(basename "$pool")"; }
  echo "$sha  $file" | sha256sum -c --quiet - || { rm -f "$file"; exit 1; }
  dpkg-deb -x "$file" "$TOOLS"
done
export PATH="$TOOLS/usr/sbin:$TOOLS/sbin:$PATH"
export LANG=C.UTF-8 LC_ALL=C.UTF-8 TZ=UTC MTOOLS_SKIP_CHECK=1

# FAT32, made in /tmp (the folder shared with Windows is slow), then copied.
rm -rf /tmp/d8-fat && mkdir /tmp/d8-fat && python3 /k/d8.py tree /tmp/d8-fat fat32
img=/tmp/d8-fat32.img
rm -f "$img" && truncate -s 96M "$img"
mkfs.vfat -F 32 -n HELIXFAT -i 48454c58 "$img" > /dev/null
(cd /tmp/d8-fat && for f in *; do mcopy -i "$img" -s -m -Q -- "$f" ::/; done)
mattrib -i "$img" +r ::/solo-lectura.txt
fsck.fat -n "$img" > /tmp/fsck.txt || { cat /tmp/fsck.txt; exit 1; }
if losetup -f > /dev/null 2>&1; then
  mkdir -p /mnt/d8 && mount -t vfat -o loop,ro,utf8,shortname=mixed,uid=1000,gid=1000,fmask=0177,dmask=0077 "$img" /mnt/d8
  python3 /k/d8.py listing /mnt/d8 --sha > "$OUT/d8-fat32.list"
  umount /mnt/d8
fi
cp "$img" "$OUT/d8-fat32.img"

# exFAT.
img=/tmp/d8-exfat.img
rm -f "$img" && truncate -s 64M "$img"
mkfs.exfat -L Memoria "$img" > /dev/null
rm -rf /tmp/d8-ex && mkdir /tmp/d8-ex && python3 /k/d8.py tree /tmp/d8-ex exfat
python3 /k/d8.py exfat-fill "$img" /tmp/d8-ex
fsck.exfat -n "$img" > /tmp/fsck.txt || { cat /tmp/fsck.txt; exit 1; }
python3 /k/d8.py listing /tmp/d8-ex --sha > "$OUT/d8-exfat.list"
cp "$img" "$OUT/d8-exfat.img"

for f in d8-fat32 d8-exfat; do sha256sum "$OUT/$f.img" | cut -d" " -f1 > "$OUT/$f.sha256"; done
echo "[d8] the sticks: FAT32 $(cat "$OUT/d8-fat32.sha256" | cut -c1-16), exFAT $(cat "$OUT/d8-exfat.sha256" | cut -c1-16); $(grep -c . /tmp/fsck.txt) lines of fsck.exfat: $(tail -1 /tmp/fsck.txt)"
