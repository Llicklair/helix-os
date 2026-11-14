#!/usr/bin/env bash
# ampliacion.md, I1: the installer's check on the host, with no boot. In the Hélix Live builder
# container (helix-os-builder: Python, gdisk, dosfstools and mtools), with the kernel folder at /k
# and a folder with helix-install (built for x86_64-unknown-linux-musl, copied out of target/) at
# /i1:
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W)/kernel:/k:ro" -v "<that folder>:/i1:ro" helix-os-builder bash /k/i1-host.sh
#
# 1. helixfs.py makes a sealed system's image (its fixed tree, version 1), and helix-install
#    --image installs it, with a loader (LOADER, or 2.6 MB of random bytes), on a disk of 1 GiB in
#    a file: the same code that writes /dev/helix/disk/N on Hélix.
# 2. The disk is read by code of its own: helix-install --check, and kernel/i1.py (in Python: the
#    GPT and its CRC32s, the system's partition byte for byte, the data volume by helixfs.py's own
#    check, the person's home and accounts).
# 3. The yardstick: sgdisk --verify; fsck.fat -n on the ESP; mtools reads its files, the loader
#    the same bytes.
# 4. The data volume alone (helix-install --data-volume) is byte for byte what helixfs.py makes of
#    the same tree with --empty --version 3.
set -uo pipefail
INSTALL=${INSTALL:-/i1/helix-install}
W=/tmp/i1host
fail=0
bad() {
  echo "[i1-host] $*"
  fail=1
}
rm -rf "$W" && mkdir -p "$W"
export MTOOLS_SKIP_CHECK=1

# 1. An installed disk, in a file.
python3 /k/helixfs.py "$W/sys.img" > /dev/null || exit 1
if [ -n "${LOADER:-}" ] && [ -f "$LOADER" ]; then
  cp "$LOADER" "$W/loader.efi"
else
  head -c 2675200 /dev/urandom > "$W/loader.efi"
fi
echo puerta-marcos | "$INSTALL" --image "$W/disk.img" --size $((1 << 30)) --system-image "$W/sys.img" \
  --loader "$W/loader.efi" --user marcos --full-name "Marcos Pérez" --uid 1002 --password-stdin --seed 42 \
  > "$W/install.log" || bad "helix-install --image failed"
sed "s/^/  /" "$W/install.log"
grep -q "^I1 done$" "$W/install.log" || bad "helix-install did not say it was done"

# 2. Read with code of its own.
"$INSTALL" --check "$W/disk.img" --system-image "$W/sys.img" --loader "$W/loader.efi" | sed "s/^/  /"
"$INSTALL" --check "$W/disk.img" --system-image "$W/sys.img" --loader "$W/loader.efi" | grep -q "^I1 check: good$" ||
  bad "helix-install --check does not find the disk good"
python3 /k/i1.py disk "$W/disk.img" "$W/sys.img" "$W/loader.efi" marcos 1002 "$W/parts" | sed "s/^/  /"
python3 /k/i1.py disk "$W/disk.img" "$W/sys.img" "$W/loader.efi" marcos 1002 "$W/parts" > /dev/null ||
  bad "i1.py does not find the disk good"

# 3. The yardstick.
sgdisk --verify "$W/disk.img" > "$W/sgdisk.txt" 2>&1
sed "s/^/  [sgdisk] /" "$W/sgdisk.txt"
grep -q "No problems found" "$W/sgdisk.txt" || bad "sgdisk --verify finds problems"
for n in 1 2 3; do
  sgdisk -i "$n" "$W/disk.img" | grep -E "Partition GUID code|First sector|Last sector|Partition name" | sed "s/^/  [sgdisk $n] /"
done
fsck.fat -n -v "$W/parts/esp.img" > "$W/fsck.txt" 2>&1
code=$?
sed "s/^/  [fsck.fat] /" "$W/fsck.txt"
[ "$code" = 0 ] || bad "fsck.fat -n says the ESP is not good (exit $code)"
grep -q "32 bit entries" "$W/fsck.txt" || bad "fsck.fat does not see FAT32 (32-bit entries)"
mdir -/ -a -i "$W/parts/esp.img" :: | sed "s/^/  [mdir] /"
mcopy -n -i "$W/parts/esp.img" ::/EFI/BOOT/BOOTX64.EFI "$W/loader-back.efi" && cmp -s "$W/loader-back.efi" "$W/loader.efi" &&
  echo "  [mtools] \\EFI\\BOOT\\BOOTX64.EFI is the loader, byte for byte" || bad "mtools does not read the loader back"
[ "$(mtype -i "$W/parts/esp.img" ::/HELIX/PROGRAMS/system.boot)" = installed ] &&
  echo "  [mtools] \\HELIX\\PROGRAMS\\system.boot, by its long name, says: installed" || bad "mtools does not read system.boot"

# 4. The data volume, beside helixfs.py's. (The tree is given by --import, not --folder and --text:
#    helixfs.py's tree() reuses the name `folders` in its loop over the files, and with --text a
#    --folder is not made; noted for whoever keeps helixfs.py.)
rm -rf "$W/datatree" && python3 /k/helixfs.py --check "$W/parts/data.img" --tree "$W/datatree" | sed "s/^/  /"
used=$("$INSTALL" --data-volume "$W/dv.img" --blocks 100000 --user marcos --uid 1002 --accounts "$W/datatree/.helix" |
  sed -n "s/.*blocks, \([0-9]*\) used.*/\1/p")
[ -n "$used" ] || bad "helix-install --data-volume said nothing"
"$INSTALL" --data-volume "$W/dv.img" --blocks $((used + 4 * 256)) --user marcos --uid 1002 --accounts "$W/datatree/.helix" |
  sed "s/^/  /"
rm -rf "$W/stage" && mkdir -p "$W/stage/.helix" "$W/stage/marcos" &&
  cp "$W/datatree/.helix/passwd" "$W/datatree/.helix/group" "$W/datatree/.helix/shadow" "$W/stage/.helix/" &&
  chmod 644 "$W/stage/.helix/"*
python3 /k/helixfs.py "$W/ref.img" --empty --version 3 --free-mib 4 --import "$W/stage" \
  --owner /=0:0:0755 --owner /.helix=0:0:0755 --owner /.helix/passwd=0:0:0644 --owner /.helix/group=0:0:0644 \
  --owner /.helix/shadow=0:0:0600 --owner /marcos=1002:1002:0700 | sed "s/^/  /"
if cmp -s "$W/dv.img" "$W/ref.img"; then
  echo "  the data volume: byte for byte what helixfs.py --empty --version 3 makes ($(sha256sum < "$W/ref.img" | cut -c1-16)...)"
else
  bad "the data volume is not what helixfs.py makes: $(cmp "$W/dv.img" "$W/ref.img" | head -1)"
fi
[ "$fail" = 0 ] && echo "[i1-host] all good"
[ "$fail" = 0 ]
