#!/bin/sh
# Hito N13 (docs/nucleo.md): the init of kernel/n13.sh's Linux, Ubuntu's 6.8 booted with OVMF, as
# Linux is the yardstick. It runs the same steps as Hélix's boot test (n13-steps.sh), with the
# same programs, as the same user (1000, helix: the uid Hélix's Linux personality gives), and
# says "N13 shot N" after each, as Hélix does.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
busybox chmod 1777 /tmp
# The loopback interface, up, as every Linux system brings it up when it starts: without it,
# 127.0.0.1 is "Network is unreachable", and the kiosk never reaches serve.py (2026-11-14, the
# first time this side ran). On Hélix, 127.0.0.1 is always there (sockets.rs).
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
# The screen and the input, for the user the steps run as: on Hélix they are the program's.
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
echo "HELIX-N13-LINUX: /dev/fb0 $(busybox ls -l /dev/fb0 2>&1 | busybox wc -l), input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
as_helix() { busybox su -s /bin/sh -c "sh /usr/share/helix/n13-steps.sh $1" helix; }
for step in start kill input; do
  as_helix "$step" || break
  case "$step" in start) echo "N13 shot 1" ;; kill) echo "N13 shot 2" ;; input) echo "N13 shot 3" ;; esac
done
as_helix end
echo "HELIX-N13-LINUX: done"
busybox poweroff -f
