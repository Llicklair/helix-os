#!/bin/sh
# ampliacion.md, J1: the init of kernel/j1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It runs the same steps as Hélix's boot test (j1-steps.sh), with the same
# programs, as the same user (1000, helix), and says "J1 shot N" after the same ones, and the two
# marks of the quiet, as Hélix does. The network stays down (eth0 not up: no route) until the
# step offline is done; then, where Hélix's person approves it, its virtio_net and BusyBox's
# udhcpc bring it up, with what DHCP gave (the address, the route and /etc/resolv.conf), as
# r1-init.sh does.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
busybox chmod 1777 /tmp
# The host takes this line as where Linux starts (the firmware's frames are before it).
echo "HELIX-J1-LINUX: init, the network not up yet"
# The loopback interface, up, as every Linux does when it starts (n13-init.sh, c1-init.sh): on
# Hélix, 127.0.0.1 is always there (sockets.rs).
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
# The screen and the input, for the user the steps run as: on Hélix they are the program's.
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
# The text console stops drawing on the framebuffer (KDSETMODE, KD_GRAPHICS), as helix-display asks
# for it: as the user it gets EPERM, and the first runs' screenshots had "^L", the address and F11's
# escapes drawn by the console over the ground and the window (helix-display keeps the console open,
# and its line discipline echoes what is typed). stty -echo does not stay: Linux resets a VT's
# termios at each open. Hélix has no console under helix-display. The mode stays after the close.
python3.12 -c 'import fcntl, os; fcntl.ioctl(os.open("/dev/tty1", os.O_RDWR), 0x4B3A, 1)' \
  || echo "HELIX-J1-LINUX: the console still draws"
echo "HELIX-J1-LINUX: input devices $(busybox ls /dev/input | busybox tr '\n' ' ')"
busybox cat > /tmp/udhcpc.sh << 'EOF'
#!/bin/sh
case "$1" in
  bound | renew)
    busybox ip addr flush dev "$interface"
    busybox ip addr add "$ip/$mask" broadcast "${broadcast:-+}" dev "$interface"
    for r in $router; do busybox ip route add default via "$r" dev "$interface"; done
    : > /etc/resolv.conf
    for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
    echo "HELIX-J1-LINUX: the network on: address $ip, router $router, DNS $dns"
    ;;
esac
EOF
busybox chmod +x /tmp/udhcpc.sh
as_helix() { busybox su -s /bin/sh -c "sh /usr/share/helix/j1-steps.sh $1" helix; }
shot=0
ok=1
for step in start offline; do
  as_helix "$step" || { ok=0; break; }
  shot=$((shot + 1))
  echo "J1 shot $shot"
done
if [ "$ok" = 1 ]; then
  echo "HELIX-J1-LINUX: turning the network on (eth0 sent $(busybox cat /sys/class/net/eth0/statistics/tx_packets) frames until now)"
  busybox ip link set eth0 up
  busybox udhcpc -i eth0 -s /tmp/udhcpc.sh -q -t 10 -T 2 > /tmp/udhcpc.log 2>&1
  as_helix close || ok=0
fi
if [ "$ok" = 1 ]; then
  echo "J1 mark quiet from"
  as_helix blank || ok=0
  echo "J1 mark quiet to"
fi
if [ "$ok" = 1 ]; then
  shot=3
  echo "J1 shot 3"
  for step in page link back forward download wrongname expired; do
    as_helix "$step" || break
    shot=$((shot + 1))
    echo "J1 shot $shot"
  done
fi
as_helix end
echo "HELIX-J1-LINUX: done"
busybox poweroff -f
