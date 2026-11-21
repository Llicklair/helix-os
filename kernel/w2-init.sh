#!/bin/sh
# ampliacion.md, W2: the init of kernel/w2.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It runs the same steps as Hélix's boot test (w2-steps.sh), with the same Wine,
# the same prefix template and the same programs, as the same user (1000, helix, at home in
# /wine), and says "W2 shot N" after each, as Hélix does.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
busybox chmod 1777 /tmp
# The loopback interface, up, as n13-init.sh does: serve.py is on 127.0.0.1.
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
# The screen and the input, for the user the steps run as: on Hélix they are the program's.
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
# The initramfs is root's: helix's home is its own, as on Hélix's disk (where all is user 1000's).
busybox chown 1000:1000 /wine
echo "HELIX-W2-LINUX: /dev/fb0 $(busybox ls -l /dev/fb0 2>&1 | busybox wc -l), input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
as_helix() { busybox su -s /bin/sh -c "sh /usr/share/helix/w2-steps.sh $1" helix; }
shot=0
for step in start dialog saved program input close; do
  as_helix "$step" || break
  shot=$((shot + 1))
  echo "W2 shot $shot"
done
as_helix end
echo "HELIX-W2-LINUX: done"
busybox poweroff -f
