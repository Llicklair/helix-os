#!/bin/sh
# ampliacion.md, O1: the init of kernel/o1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It runs the same steps as Hélix's boot test (o1-steps.sh), with the same programs,
# as the same user (1000, helix), and says "O1 ready N" and "O1 shot N" after each, as Hélix does;
# the step `other` runs as another account, ana (1001), as Hélix's boot runs it with linux-check
# entra.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
busybox chmod 1777 /tmp
# The loopback interface, up, as n13-init.sh does: without it 127.0.0.1 is "Network is
# unreachable" and the kiosk never reaches serve.py. On Hélix, 127.0.0.1 is always there.
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
# The screen and the input, for the user the steps run as: on Hélix they are the program's.
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
# The text console stops drawing on the framebuffer (KD_GRAPHICS) as root, as J1's init does: as the
# user, helix-display's own ask can get EPERM, and the console echoes what is typed.
python3.12 -c 'import fcntl, os; fcntl.ioctl(os.open("/dev/tty1", os.O_RDWR), 0x4B3A, 1)' \
  || echo "HELIX-O1-LINUX: the console still draws"
echo "HELIX-O1-LINUX: /dev/fb0 $(busybox ls -l /dev/fb0 2>&1 | busybox wc -l), input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
as() { busybox su -s /bin/sh -c "sh /usr/share/helix/o1-steps.sh $2" "$1"; }
ok=1
for step in "start ready 1" "calc shot 1" "editor ready 2" "dialog ready 3" "saved shot 2" "pasted shot 3" "note shot 4"; do
  set -- $step
  as helix "$1" || { ok=0; break; }
  echo "O1 $2 $3"
done
if [ "$ok" = 1 ]; then
  as helix bus
  as ana other
fi
as helix end
echo "HELIX-O1-LINUX: done"
busybox poweroff -f
