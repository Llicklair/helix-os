#!/usr/bin/env bash
# ampliacion.md, F1 and T1: F1.2, F1.3 and T1.3 on Hélix. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after the disk is made (with
# helix-session, kernel/desktop.d, ui/ and ui/test/session_check.py).
#
# Two system boots (`system.boot`) of one data volume with /ana (1001, 0700) and /helix (1000,
# 0700) with secreto.txt (0600), with the test file f1.boot saying which (tests_f1.rs), QEMU's
# virtio keyboard (kbd0), the screen and its QMP. In each, ana enters at the greeter (f1.py), and
# the boot runs session_check.py as her against her session's serve.py: boot 1 writes a note and
# reads it with cat in a terminal (F1.2), asks for what is outside her home (F1.3) and runs id
# (T1.3); boot 2 reads the note again (F1.2). Here: the note's token, the same in both boots, and
# the data volume whole between them (helixfs.py --check).
#   bash /k/f1.sh                     (F1_TIMEOUT: each boot cut at so many seconds, 7200)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-f1
HOME_IMG=/tmp/f1-home.img
STAGE=/tmp/f1-stage
LIMIT=${F1_TIMEOUT:-7200}
fail=0
bad() {
  echo "[f1] $*"
  fail=1
}
mkdir -p "$OUT/f1"
rm -rf "$STAGE" && mkdir -p "$STAGE/ana" "$STAGE/helix" && echo "lo de helix" > "$STAGE/helix/secreto.txt"
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --import "$STAGE" \
  --owner /ana=1001:1001:0700 --owner /helix=1000:1000:0700 --owner /helix/secreto.txt=1000:1000:0600 | tail -1 || exit 1
for n in 1 2; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo system > "$ESP/HELIX/PROGRAMS/system.boot"
  echo "$n" > "$ESP/HELIX/PROGRAMS/f1.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-f1.fd
  rm -f /tmp/qmp-f1.sock "$OUT/f1-serial-$n.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-f1.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/f1-serial-$n.log -qmp unix:/tmp/qmp-f1.sock,server=on,wait=off &
  qemu=$!
  python3 /k/f1.py person /tmp/qmp-f1.sock "$OUT/f1-serial-$n.log" "$OUT/f1" "$LIMIT" || bad "boot $n: the person could not do their part"
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: F1\|HELIX-KERNEL: T1\|HELIX-F1\|HELIX-BOOT\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL" "$OUT/f1-serial-$n.log" | sed "s/\r//; s/^/  /"
  echo "[f1] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/f1-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
  python3 /k/helixfs.py --check "$HOME_IMG" | tail -2 | sed "s/^/  /"
  python3 /k/helixfs.py --check "$HOME_IMG" | grep -q "good" || bad "boot $n: the data volume is not whole"
done
# F1.2: the note boot 1 wrote is the one boot 2 read (session_check.py says its token in each).
t1=$(grep -ao "F1.2 token [0-9a-f]\{12\}" "$OUT/f1-serial-1.log" | head -1)
t2=$(grep -ao "F1.2 token [0-9a-f]\{12\}" "$OUT/f1-serial-2.log" | head -1)
if [ -n "$t1" ] && [ "$t1" = "$t2" ]; then
  echo "[f1] F1.2, the note of boot 1 in boot 2: yes ($t1)"
else
  bad "F1.2, the note of boot 1 in boot 2: NO (boot 1: ${t1:-none}; boot 2: ${t2:-none})"
fi
[ "$fail" = 0 ]
