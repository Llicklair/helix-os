#!/usr/bin/env bash
# docs/nucleo.md, N16: a driver of Linux, untouched, as a task. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after kernel/run.sh made the disk
# with Ubuntu's 8139cp.ko (ONLY=N16 fetches its package) and linuxkpi. One boot of the sealed disk
# with the boot file n16.boot (tests_n16.rs) and QEMU's RTL8139 on its user network: the kernel
# starts linuxkpi with the card and the module, and what the driver does is on the serial port.
#   bash /k/n16.sh                    (N16_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n16
LIMIT=${N16_TIMEOUT:-1800}
MAC=52:54:00:12:34:56
fail=0
bad() {
  echo "[n16] $*"
  fail=1
}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo n16 > "$ESP/HELIX/PROGRAMS/n16.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-n16.fd
serial=$OUT/n16-serial.log
rm -f "$serial"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-n16.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -netdev user,id=n0 -device rtl8139,netdev=n0,mac=$MAC \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$serial
code=$?
grep -a "HELIX-KERNEL: N16\|linuxkpi\|linux: \|PANIC\|panicked" "$serial" | sed "s/\r//; s/^/  /"
echo "[n16] QEMU exit $code"
said() { grep -aq "$1" "$serial"; }
said "N16.1 the driver, untouched: PASS" || bad "D1: the module on the disk is not Ubuntu's 8139cp.ko"
said "asks for 96 functions of Linux" || bad "D2: linuxkpi did not read what the module asks for"
said "N16.2 it asks only for what it is given: PASS" || bad "D2: a module with a changed name was not refused"
said "asks for what linuxkpi does not give: jiffiez" || bad "D2: linuxkpi did not say which name it does not give"
said "init_module gave 0" || bad "the module's init_module failed, or never ran"
said "the driver takes the card 10ec:8139" || bad "the driver did not take the RTL8139"
said "probe gave 0" || bad "the driver's probe failed"
said "eth0 registered, its address $MAC" || bad "eth0 was not registered with the card's address ($MAC)"
said "eth0 opened (ndo_open gave 0)" || bad "eth0 did not open"
said "eth0 has its link" || bad "eth0 never saw its link"
said "N16.3 isolated: what is not its card's: PASS" || bad "D3: linuxkpi read past its card's registers and was not stopped"
said "N16.3 isolated: PASS" || bad "linuxkpi did not keep running"
said "N16.5 the immune system learns it and judges it: PASS" || bad "D5: the immune system did not learn linuxkpi, or judged it above log"
[ "$fail" = 0 ] && echo "[n16] the driver of Linux found its card, opened it and saw its link"
[ "$fail" = 0 ]
