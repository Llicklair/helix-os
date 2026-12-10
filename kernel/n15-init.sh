#!/bin/sh
# Hito N15 (docs/nucleo.md): the init of kernel/n15.sh's Linux, Ubuntu's 6.8 booted with OVMF, as
# Linux is the yardstick. Its tree is the one Hélix's disk has for N15 (kernel/n15-tree.sh). It
# brings eth0 up with BusyBox's udhcpc (on Hélix the stack asks for its address itself), says the
# network as Hélix's kernel does, then "N15 ready", and runs the same steps as Hélix's boot test
# (n15-steps.sh).
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs -o mode=1777 tmp /tmp
# The host takes this line as where Linux starts (the firmware's frames are before it).
echo "HELIX-N15-LINUX: init, the network not up yet"
busybox ip link set lo up
# udhcpc's script: the address and the route it got, and nothing else. /etc/resolv.conf stays the
# tree's (nameserver 10.0.2.2), as on Hélix.
busybox cat > /tmp/udhcpc.sh << 'EOF'
#!/bin/sh
case "$1" in
  deconfig)
    busybox ip addr flush dev "$interface"
    busybox ip link set "$interface" up
    ;;
  bound | renew)
    busybox ip addr flush dev "$interface"
    busybox ip addr add "$ip/$mask" dev "$interface"
    set -- $router
    [ -n "$1" ] && busybox ip route add default via "$1" dev "$interface"
    echo "HELIX-N15-LINUX: N15 network: address $ip gateway $1 dns $dns"
    ;;
esac
EOF
busybox chmod 755 /tmp/udhcpc.sh
# N16 (kernel/n15.sh with NIC=rtl8139): the RTL8139's driver is a module, and the tree brings it
# with the one it needs, the very 8139cp.ko Hélix runs through linuxkpi.
if [ -d /lib/n15-modules ]; then
  busybox insmod /lib/n15-modules/mii.ko && busybox insmod /lib/n15-modules/8139cp.ko &&
    echo "HELIX-N15-LINUX: 8139cp.ko loaded"
fi
busybox ip link set eth0 up
busybox udhcpc -f -q -n -t 5 -T 2 -i eth0 -s /tmp/udhcpc.sh
echo "N15 ready"
for step in start client restart server refused law local end; do
  sh /usr/share/helix/n15-steps.sh "$step"
done
echo "HELIX-N15-LINUX: done"
busybox poweroff -f
