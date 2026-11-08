#!/usr/bin/env bash
# ampliacion.md, U1: users, without root. Runs inside the Hélix Live builder container, with
# kernel/out at /out, the kernel folder at /k and the helix-os-work volume at /work, after the
# disk is made.
#
# 1. `linux-check usuarios`, on Hélix and on Linux (kernel/both.sh): the same lines.
# 2. The host makes home.img, the data volume of V1, with /ana, ana's (1001) and 0700, as an
#    installer would. Hélix boots twice with the sealed disk, the data volume, QEMU's virtio
#    keyboard (kbd0), the screen and its QMP, with the boot file u1.boot saying which boot
#    (tests_u1.rs). When the boot says so, u1.py logs in at helix-term and reads the screen; its
#    checks and the boot's own have to pass.
#   bash /k/u1.sh                     (U1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-u1
HOME_IMG=/tmp/u1-home.img
LIMIT=${U1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[u1] $*"
  fail=1
}

# 1. The same as Linux.
PIECE=U1 RUN="/usr/bin/linux-check usuarios" bash /k/both.sh || bad "linux-check usuarios: not the same as Linux"

# 2. The screen, two boots of one data volume.
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
for n in 1 2; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$n" > "$ESP/HELIX/PROGRAMS/u1.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-u1.fd
  rm -f /tmp/qmp-u1.sock "$OUT/u1-serial-$n.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-u1.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/u1-serial-$n.log -qmp unix:/tmp/qmp-u1.sock,server=on,wait=off &
  qemu=$!
  python3 /k/u1.py person /tmp/qmp-u1.sock "$OUT/u1-serial-$n.log" "$OUT" "$n" "$LIMIT" ||
    bad "boot $n: the screen did not show what it had to"
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: U1\|HELIX-U1\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/u1-serial-$n.log" | sed "s/\r//; s/^/  /"
  echo "[u1] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/u1-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
done
[ "$fail" = 0 ]
