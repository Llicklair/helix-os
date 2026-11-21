#!/bin/sh
# ampliacion.md, X1: the init of kernel/x1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It runs the same steps as Hélix's boot test (x1-steps.sh), with the same programs,
# as the same user (1000, helix), and says "X1 shot N" after each, as Hélix does.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
# The pseudoterminals, as every Linux mounts them: xterm opens one for its shell (without them it
# ends at once). On Hélix they are the personality's (Y1).
busybox mkdir -p /dev/pts && busybox mount -t devpts -o mode=620,ptmxmode=666 devpts /dev/pts
busybox chmod 1777 /tmp
# The loopback interface, up, as n13-init.sh and c1-init.sh do: without it 127.0.0.1 is "Network
# is unreachable" and the kiosk never reaches serve.py.
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
# The screen and the input, for the user the steps run as: on Hélix they are the program's.
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
echo "HELIX-X1-LINUX: /dev/fb0 $(busybox ls -l /dev/fb0 2>&1 | busybox wc -l), input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
as_helix() { busybox su -s /bin/sh -c "sh /usr/share/helix/x1-steps.sh $1" helix; }
shot=0
for step in start type move focus close xev; do
  as_helix "$step" || break
  shot=$((shot + 1))
  echo "X1 shot $shot"
done
[ "$shot" = 6 ] && as_helix events
as_helix end
echo "HELIX-X1-LINUX: done"
busybox poweroff -f
