#!/usr/bin/env bash
# ampliacion.md, A1: installed programs, which run when the person approves them, on Hélix (Linux
# has nothing like it). Runs inside the Hélix Live builder container, with kernel/out at /out and
# the kernel folder at /k, after the disk is made.
#
# The host makes home.img, the data volume of V1, with /ana (ana's, 0700), and works out the
# SHA-256 of /tmp/lc as the boot makes it (linux-check with "x" and a new line more): the boot
# file a1.sha. Hélix boots twice with the sealed disk, the data volume and QEMU's virtio keyboard
# (kbd0), with the boot file a1.boot saying which boot (tests_a1.rs); a1.py plays the person. The
# boots' own checks have to pass, and the sealed disk has to be the same after both.
#   bash /k/a1.sh                     (A1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-a1
HOME_IMG=/tmp/a1-home.img
LIMIT=${A1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[a1] $*"
  fail=1
}
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
sha=$(python3 /k/a1.py sha "$OUT/esp/HELIX/PROGRAMS/linux-check")
echo "[a1] the host: /tmp/lc will have SHA-256 $sha"
sealed_before=$(sha256sum < "$OUT/disk.img")
for n in 1 2; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$n" > "$ESP/HELIX/PROGRAMS/a1.boot"
  echo "$sha" > "$ESP/HELIX/PROGRAMS/a1.sha"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-a1.fd
  rm -f /tmp/qmp-a1.sock "$OUT/a1-serial-$n.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-a1.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/a1-serial-$n.log -qmp unix:/tmp/qmp-a1.sock,server=on,wait=off &
  qemu=$!
  python3 /k/a1.py person /tmp/qmp-a1.sock "$OUT/a1-serial-$n.log" "$LIMIT" || bad "boot $n: the person could not do their part"
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: A1\|HELIX-A1\|HELIX-PERSON\|approvals\|refused\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/a1-serial-$n.log" |
    sed "s/\r//; s/^/  /"
  echo "[a1] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/a1-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
done
[ "$(sha256sum < "$OUT/disk.img")" = "$sealed_before" ] && echo "[a1] the sealed disk, the same after both boots" ||
  bad "the sealed disk changed"
[ "$fail" = 0 ]
