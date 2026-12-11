#!/usr/bin/env bash
# docs/nucleo.md, N17: a driver of Windows, untouched, as a task. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after kernel/run.sh made the disk
# with virtio-win's netkvm.sys (ONLY=N17 fetches it) and ndiskpi. One boot of the sealed disk with
# the boot file n17.boot (tests_n17.rs) and QEMU's virtio-net (modern only; without the guest's TSO,
# with which NetKVM makes every receive buffer 64 KiB) on its user network:
# the kernel starts ndiskpi with the card and the driver, and what the driver does is on the serial
# port.
#   bash /k/n17.sh                    (N17_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n17
LIMIT=${N17_TIMEOUT:-1800}
MAC=52:54:00:12:34:56
fail=0
bad() {
  echo "[n17] $*"
  fail=1
}
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo n17 > "$ESP/HELIX/PROGRAMS/n17.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-n17.fd
serial=$OUT/n17-serial.log
rm -f "$serial"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-n17.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0,mac=$MAC,disable-legacy=on,romfile=,guest_tso4=off,guest_tso6=off \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$serial
code=$?
grep -a "HELIX-KERNEL: N17\|ndiskpi\|PANIC\|panicked" "$serial" | sed "s/\r//; s/^/  /"
echo "[n17] QEMU exit $code"
said() { grep -aq "$1" "$serial"; }
said "N17.1 the driver, untouched: PASS" || bad "W1: the driver on the disk is not virtio-win's netkvm.sys"
said "asks for 100 functions of Windows" || bad "W2: ndiskpi did not read what the driver asks for"
said "N17.2 it asks only for what it is given: PASS" || bad "W2: a driver with a changed name was not refused"
said "asks for what ndiskpi does not give: NDIS.SYS!NdisMSleeq" || bad "W2: ndiskpi did not say which name it does not give"
said "DriverEntry gave 0x0" || bad "the driver's DriverEntry failed, or never ran"
said "MiniportInitializeEx gave 0x0" || bad "the driver did not start on its card"
said "the card's address is $MAC" || bad "the driver did not give the card's address ($MAC)"
# Its link: up from the start (its general attributes), or later (NDIS_STATUS_LINK_STATE).
said "its link up\|the card has its link" || bad "the driver never said its link was up"
said "N17.3 isolated: what is not its card's: PASS" || bad "W3: ndiskpi read past its card's registers and was not stopped"
said "N17.3 isolated: PASS" || bad "ndiskpi did not keep running"
said "N17.5 the immune system learns it and judges it: PASS" || bad "W5: the immune system did not learn ndiskpi, or judged it above log"
[ "$fail" = 0 ] && echo "[n17] the driver of Windows started on its card and saw its link"
[ "$fail" = 0 ]
