#!/bin/sh
# Hito N12 (docs/nucleo.md): the init of kernel/n12.sh's Linux, Ubuntu's 6.8 booted with OVMF, as
# Linux is the yardstick. It runs the same steps as Hélix's boot test (n12-steps.sh), with the
# same server and programs, and says "N12 ready" between the first two, as Hélix does.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
busybox mkdir -p /dev/shm && busybox mount -t tmpfs shm /dev/shm
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
echo "HELIX-N12-LINUX: /dev/fb0 $(busybox ls -l /dev/fb0 2>&1 | busybox wc -l), input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
sh /usr/share/helix/n12-steps.sh start
echo "N12 ready"
sh /usr/share/helix/n12-steps.sh input
sh /usr/share/helix/n12-steps.sh shm
sh /usr/share/helix/n12-steps.sh end
echo "HELIX-N12-LINUX: done"
busybox poweroff -f
