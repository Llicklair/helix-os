#!/bin/sh
# ampliacion.md, D7: the init of kernel/d7.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. Its i8042 and atkbd are in its kernel (no modules; psmouse, a module, is not
# loaded, as D7 leaves the mouse alone). It runs the same program as Hélix's boot, linux-check
# teclas, which says "D7 ready" when the keyboard of bus 0x11 is there.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
echo "HELIX-D7-LINUX: input devices $(busybox ls /dev/input 2> /dev/null | busybox tr '\n' ' ')"
linux-check teclas 1 17
echo "HELIX-D7-LINUX: done"
busybox poweroff -f
