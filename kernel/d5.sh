#!/usr/bin/env bash
# ampliacion.md, D5: USB, an xHCI controller with a keyboard, a mouse and a tablet, on Hélix and
# on Linux, with the same input. Runs inside the Hélix Live builder container, with kernel/out at
# /out, the kernel folder at /k and the helix-os-work volume at /work, after the disk is made.
#
# 1. Hélix: the sealed disk and kernel, with the boot file d5.boot (tests_d5.rs), QEMU's qemu-xhci
#    with usb-kbd, usb-mouse and usb-tablet, and its QMP. When the boot says "D5 ready", d5.py
#    sends the input, plugs a second keyboard in and takes it out, and sends F12.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/d5-init.sh,
#    with BusyBox, linux-check and the modules of its xHCI and HID drivers. The same input.
# 3. d5.py compares the lines "D5 ..." of both, and the Hélix boot's own checks have to pass.
#   bash /k/d5.sh                     (D5_TIMEOUT: each boot cut at so many seconds, 1800)
#   D5_TRACE=1 bash /k/d5.sh          the same, and QEMU's trace of its xHCI in /out/d5-trace-*.log
#                                     (for development: tracing slows the machine down)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-d5
LIMIT=${D5_TIMEOUT:-1800}
fail=0
bad() {
  echo "[d5] $*"
  fail=1
}
# Eight ports of each kind: with one free port left, QEMU plugs a hub of its own into it, and D5
# drives only what is on a root port.
DEVICES=(-device qemu-xhci,id=xhci,p2=8,p3=8 -device usb-kbd,id=kbd0,bus=xhci.0 -device usb-mouse,id=mouse0,bus=xhci.0
  -device usb-tablet,id=tab0,bus=xhci.0)
TRACE() {
  [ "${D5_TRACE:-0}" = 1 ] && echo -trace "usb_xhci_*" -D "$OUT/d5-trace-$1.log"
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/d5.boot"
rm -f /tmp/qmp-d5h.sock "$OUT/d5-serial.log"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE d5h) $(TRACE helix) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/d5-serial.log -qmp unix:/tmp/qmp-d5h.sock,server=on,wait=off &
qemu=$!
python3 /k/d5.py inject /tmp/qmp-d5h.sock "$OUT/d5-serial.log" "$LIMIT"
wait $qemu
code=$?
grep -a "HELIX-\|^xhci" "$OUT/d5-serial.log" | sed "s/\r//; s/^/  /"
echo "[d5] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/d5-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULES=$(ls -d /work/root/lib/modules/*/kernel 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULES" ]; then
  bad "no Linux kernel or modules in the helix-os-work volume (bash os/os.sh makes them): not compared"
else
  rm -rf /tmp/d5-root && mkdir -p /tmp/d5-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/d5-root/usr/bin/
  # In the order they need each other: HID first, then the controller, which finds the devices.
  mods=()
  for m in hid/hid hid/usbhid/usbhid hid/hid-generic usb/host/xhci-pci-renesas usb/host/xhci-pci; do
    mods+=("$MODULES/drivers/$m.ko.zst")
  done
  python3 /k/d5.py cpio /tmp/d5-root /k/d5-init.sh /tmp/d5.cpio "${mods[@]}" || exit 1
  rm -f /tmp/qmp-d5l.sock "$OUT/d5-linux.log"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE d5l) $(TRACE linux) \
    -kernel "$KERNEL" -initrd /tmp/d5.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" "${DEVICES[@]}" \
    -display none -vga std -serial file:$OUT/d5-linux.log -qmp unix:/tmp/qmp-d5l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/d5.py inject /tmp/qmp-d5l.sock "$OUT/d5-linux.log" "$LIMIT"
  wait $qemu
  grep -a "HELIX-D5-LINUX\|modulo" "$OUT/d5-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-D5-LINUX: done" "$OUT/d5-linux.log" || bad "Linux's boot did not end its steps"

  # 3. The same on both.
  python3 /k/d5.py compare "$OUT/d5-serial.log" "$OUT/d5-linux.log" || bad "not the same as Linux"
fi
[ "$fail" = 0 ]
