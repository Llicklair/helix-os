#!/bin/sh
# ampliacion.md, D5: the init of kernel/d5.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It loads its HID and xHCI drivers and runs the same program as Hélix's boot,
# linux-check teclas, which says "D5 ready" when the three USB devices are there.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
for m in hid usbhid hid-generic xhci-pci-renesas xhci-pci; do
  linux-check modulo "/$m.ko.zst"
done
echo "HELIX-D5-LINUX: input devices $(busybox ls /dev/input 2> /dev/null | busybox tr '\n' ' ')"
linux-check teclas 3
echo "HELIX-D5-LINUX: done"
busybox poweroff -f
