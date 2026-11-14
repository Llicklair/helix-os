#!/usr/bin/env bash
# ampliacion.md, U2: passwords and new accounts. Runs inside the Hélix Live builder container,
# with kernel/out at /out and the kernel folder at /k, after the disk is made (with helix-session,
# kernel/desktop.d and the greeter's files).
#
# Two system boots (`system.boot`) of one data volume with /ana, with the test file u2.boot
# saying which (tests_u2.rs), QEMU's virtio keyboard (kbd0), the screen and its QMP. In boot 1
# ana changes her password, the person rejects `account eva` and approves `account luis` at the
# person's console, typing its password (u2.py), and luis enters at the greeter; boot 2 sees
# ana's new password and luis still there. Between them the host reads the data volume with its
# own code (helixfs.py --check).
#   bash /k/u2.sh                     (U2_TIMEOUT: each boot cut at so many seconds, 7200)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-u2
HOME_IMG=/tmp/u2-home.img
LIMIT=${U2_TIMEOUT:-7200}
fail=0
bad() {
  echo "[u2] $*"
  fail=1
}
mkdir -p "$OUT/u2"
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
for n in 1 2; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo system > "$ESP/HELIX/PROGRAMS/system.boot"
  echo "$n" > "$ESP/HELIX/PROGRAMS/u2.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-u2.fd
  rm -f /tmp/qmp-u2.sock "$OUT/u2-serial-$n.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-u2.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/u2-serial-$n.log -qmp unix:/tmp/qmp-u2.sock,server=on,wait=off &
  qemu=$!
  python3 /k/u2.py person /tmp/qmp-u2.sock "$OUT/u2-serial-$n.log" "$OUT/u2" "$LIMIT" || bad "boot $n: the person could not do their part"
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: U2\|HELIX-U2\|HELIX-PERSON\|accounts:\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/u2-serial-$n.log" | sed "s/\r//; s/^/  /"
  echo "[u2] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/u2-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
  # The data volume, read by the host's own code: whole, with luis's home.
  python3 /k/helixfs.py --check "$HOME_IMG" | tail -2 | sed "s/^/  /"
  python3 /k/helixfs.py --check "$HOME_IMG" | grep -q "good" || bad "boot $n: the data volume is not whole"
done
[ "$fail" = 0 ]
