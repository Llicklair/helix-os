#!/usr/bin/env bash
# E3 (docs/ampliacion.md): the NTFS sticks of the `fat` server's host tests
# (helix-user/src/bin/fat/tests.rs), made by Ubuntu's ntfs-3g without FUSE: mkntfs, ntfslabel, and
# kernel/e3-fill.py calling libntfs-3g. In a container of helix-os-builder (it has python3), with
# kernel/out at /out and the kernel folder at /k:
#   docker run --rm --platform linux/amd64 -v "$(pwd)/kernel/out:/out" -v "$(pwd)/kernel:/k:ro" helix-os-builder bash /k/e3-images.sh
# Out, in /out/e3:
#   e3-ntfs.img       64 MiB, 4 KiB clusters, with a compressed folder; checked by ntfsfix -n
#   e3-ntfs-mbr.img   the same volume in the first partition of an MBR (type 7), at sector 2048
#   e3-ntfs-512.img   512-byte clusters (an index block is 8 of them), with a compressed folder
#   e3-ntfs-64k.img   64 KiB clusters (an index block is smaller than one: its VCNs count 512
#                     bytes); no compression (NTFS has none past 4 KiB clusters)
#   *.list            e3-fill.py's listing of each
# ntfs-3g (kernel/e3-tools.txt) is downloaded once, SHA-256 checked.
set -euo pipefail
OUT=/out/e3
TOOLS=/tmp/e3-tools
MIRROR=${MIRROR:-http://es.archive.ubuntu.com/ubuntu}
mkdir -p "$OUT/debs" "$TOOLS"
grep -v '^#' /k/e3-tools.txt | grep . | while read -r sha pool; do
  file="$OUT/debs/$(basename "$pool")"
  [ -f "$file" ] || wget -q -O "$file" "$MIRROR/$pool" \
    || { rm -f "$file"; wget -q -O "$file" "https://launchpad.net/ubuntu/+archive/primary/+files/$(basename "$pool")"; }
  echo "$sha  $file" | sha256sum -c --quiet - || { rm -f "$file"; exit 1; }
  dpkg-deb -x "$file" "$TOOLS"
done
export PATH="$TOOLS/sbin:$TOOLS/bin:$PATH" LD_LIBRARY_PATH="$TOOLS/lib/x86_64-linux-gnu"
export LANG=C.UTF-8 LC_ALL=C.UTF-8 TZ=UTC

make() { # name, cluster, label, serial, compress
  local img="$OUT/$1.img"
  rm -f "$img"
  truncate -s 64M "$img"
  mkntfs -F -Q -q -T -c "$2" -s 512 -L "$3" "$img"
  ntfslabel --new-serial="$4" "$img" >/dev/null
  python3 /k/e3-fill.py "$img" "$OUT/$1.list" "$2" ${5:-}
  ntfsfix -n "$img" >/dev/null
}
make e3-ntfs 4096 "Disco de Windows" 4845584E54465331 compress
make e3-ntfs-512 512 pequeño 4845584E54465332 compress
make e3-ntfs-64k 65536 grande 4845584E54465333

# What the tests count on, said by ntfs-3g itself: the compressed folder's files, the sparse file
# and the one whose run list needs an attribute list.
info() { ntfsinfo -F "$2" "$OUT/$1.img" 2>/dev/null; }
info e3-ntfs /comprimido/texto.txt | grep "Compressed" >/dev/null || { echo "texto.txt is not compressed"; exit 1; }
info e3-ntfs /disperso.bin | grep -i "sparse" >/dev/null || { echo "disperso.bin is not sparse"; exit 1; }
info e3-ntfs /fragmentos/salteado.bin | grep -F '$ATTRIBUTE_LIST' >/dev/null || { echo "salteado.bin has no attribute list"; exit 1; }

python3 - "$OUT/e3-ntfs.img" "$OUT/e3-ntfs-mbr.img" <<'EOF'
import struct, sys
fs = open(sys.argv[1], 'rb').read()
mbr = bytearray(512)
mbr[446:462] = struct.pack('<B3sB3sII', 0, b'\0\0\0', 0x07, b'\0\0\0', 2048, len(fs) // 512)
mbr[510:512] = b'\x55\xaa'
with open(sys.argv[2], 'wb') as f:
    f.write(bytes(mbr) + bytes(2047 * 512) + fs)
EOF
cp "$OUT/e3-ntfs.list" "$OUT/e3-ntfs-mbr.list"
cd "$OUT" && sha256sum ./*.img > images.sha256
echo "E3 images in $OUT:"
ls -la "$OUT"
