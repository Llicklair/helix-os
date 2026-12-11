#!/bin/sh
# Hito N18 (docs/nucleo.md), N18.7: the init of kernel/n18.sh's Linux, Ubuntu's 6.8.0-155 booted
# with OVMF in the same emulated machine, with the same two cards: the virtio-net with Linux's own
# virtio_net (built in) and the RTL8139 with the very 8139cp.ko Hélix runs through linuxkpi. Its
# tree is the disk's (disk.cpio: BusyBox, glibc, N10's Wine and its prefix) and, over it, curl.exe,
# the steps, the two modules and the Kerberos libraries Wine loads (on Hélix's disk they come with
# the desktop's tree). Each card asks DHCP with BusyBox's udhcpc (on Hélix the stack does), and the
# same steps run, as user 1000 as on Hélix: Wine's session, the downloads one after the other and
# at once. Linux has no law and no immune system of Hélix's: no `law` step.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs -o mode=1777 tmp /tmp
echo "HELIX-N18-LINUX: init, the network not up yet"
busybox ip link set lo up
# udhcpc's script: the address, and a default route only if there is none yet (the first card's).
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
    busybox ip route show default | busybox grep -q . || busybox ip route add default via "$1" dev "$interface"
    echo "HELIX-N18-LINUX: $interface: address $ip gateway $1"
    ;;
esac
EOF
busybox chmod 755 /tmp/udhcpc.sh
busybox insmod /lib/n18-modules/mii.ko && busybox insmod /lib/n18-modules/8139cp.ko &&
  echo "HELIX-N18-LINUX: 8139cp.ko loaded"
for i in $(busybox ls /sys/class/net | busybox grep -v '^lo$'); do
  echo "HELIX-N18-LINUX: $i is $(busybox basename "$(busybox readlink /sys/class/net/$i/device/driver)")"
  busybox ip link set "$i" up
  busybox udhcpc -f -q -n -t 5 -T 2 -i "$i" -s /tmp/udhcpc.sh
done
echo "N18 ready"
# As user 1000 (`helix`, whose prefix /wine/pfx is): BusyBox's su, which root may use without a
# password (this BusyBox has no chpst).
for step in wine each both end; do
  busybox su -s /bin/sh helix -c "sh /usr/share/helix/n18-steps.sh $step"
done
echo "HELIX-N18-LINUX: done"
busybox poweroff -f
