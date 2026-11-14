#!/bin/sh
# ampliacion.md, R1: the init of kernel/r1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick: its virtio_net, BusyBox's udhcpc with a script that sets what DHCP gave (the
# address, the default route and /etc/resolv.conf), and then the same program as Hélix's boot,
# linux-check red, with the cable, without it and with it again (r1.py pulls it by QMP when it
# reads R1-WAIT).
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
busybox mkdir -p /etc
busybox ip link set lo up
busybox ip link set eth0 up
busybox cat > /tmp/udhcpc.sh << 'EOF'
#!/bin/sh
case "$1" in
  bound | renew)
    busybox ip addr flush dev "$interface"
    busybox ip addr add "$ip/$mask" broadcast "${broadcast:-+}" dev "$interface"
    for r in $router; do busybox ip route add default via "$r" dev "$interface"; done
    : > /etc/resolv.conf
    for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
    ;;
esac
EOF
busybox chmod +x /tmp/udhcpc.sh
busybox udhcpc -i eth0 -s /tmp/udhcpc.sh -q -t 10 -T 2 > /tmp/udhcpc.log 2>&1
echo "HELIX-R1-LINUX: udhcpc: $(busybox tail -n 1 /tmp/udhcpc.log)"
linux-check red with
echo "R1-WAIT unplug"
while [ "$(busybox cat /sys/class/net/eth0/carrier)" != 0 ]; do busybox sleep 0.2; done
busybox sleep 2
linux-check red without
echo "R1-WAIT plug"
while [ "$(busybox cat /sys/class/net/eth0/carrier)" != 1 ]; do busybox sleep 0.2; done
busybox sleep 8
linux-check red again
echo "HELIX-R1-LINUX: done"
busybox poweroff -f
