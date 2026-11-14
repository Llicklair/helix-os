#!/usr/bin/env bash
# ampliacion.md, R2: the desktop with the network, on Hélix, through ui/serve.py as the page asks
# it, on QEMU's user network (DHCP gives 10.0.2.15, the router is 10.0.2.2 and the DNS 10.0.2.3)
# with a virtio-net card, net0, whose cable r2.py pulls by QMP, and the virtio keyboard for the
# person's console. Runs inside the Hélix Live builder container, with kernel/out at /out and the
# kernel folder at /k, after the disk is made (it needs /usr/share/helix/settings-check.py and the
# shell's files on the disk: see the report of R2 and S2).
#
# One boot with the boot file settings.boot saying r2 (tests_settings.rs): R2.3, the network off,
# POST /network proposes, the person approves (r2.py), GET /network says connected; R2.2, GET
# /network and linux-check red with the cable and without it, which r2.py compares.
#   bash /k/r2.sh                     (R2_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-r2
LIMIT=${R2_TIMEOUT:-1800}
fail=0
bad() {
  echo "[r2] $*"
  fail=1
}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo r2 > "$ESP/HELIX/PROGRAMS/settings.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-r2.fd
rm -f /tmp/qmp-r2.sock "$OUT/r2-serial.log"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-r2.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0,id=net0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/r2-serial.log -qmp unix:/tmp/qmp-r2.sock,server=on,wait=off &
qemu=$!
python3 /k/r2.py drive /tmp/qmp-r2.sock "$OUT/r2-serial.log" "$LIMIT" || bad "the person or the cable could not do their part"
wait $qemu
code=$?
grep -a "HELIX-KERNEL: settings\|HELIX-SETTINGS\|HELIX-R2\|HELIX-PERSON: proposal\|R2\.\|net: the cable" "$OUT/r2-serial.log" | sed "s/\r//; s/^/  /"
echo "[r2] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/r2-serial.log"; then
  bad "Hélix's boot did not pass"
fi
python3 /k/r2.py compare "$OUT/r2-serial.log" || bad "R2.2: GET /network does not say what linux-check red says"
[ "$fail" = 0 ]
