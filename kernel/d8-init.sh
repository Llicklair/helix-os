#!/bin/sh
# ampliacion.md, D8: the init of kernel/d8.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It loads usb-storage, its xHCI driver, nls_iso8859-1 (vfat's iocharset) and exfat
# (vfat is in the kernel), mounts the FAT32 stick as udisks would for helix (its files 0600, its
# folders 0700), and runs the same steps as Hélix (kernel/d8-steps.sh); then, when the person has
# swapped the sticks, the exFAT one, read only.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
for m in usb-storage xhci-pci-renesas xhci-pci nls_iso8859-1 exfat; do
  linux-check modulo "/$m.ko.zst"
done
WHO="uid=1000,gid=1000,fmask=0177,dmask=0077"
# The stick of `sectors` sectors, once it is there: its /dev/sdX.
stick() {
  i=0
  while [ $i -lt 240 ]; do
    for b in /sys/block/sd*; do
      [ -e "$b/size" ] && [ "$(cat "$b/size")" = "$1" ] && { echo "/dev/${b##*/}"; return 0; }
    done
    sleep 1
    i=$((i + 1))
  done
  return 1
}
dev=$(stick 196608)
echo "HELIX-D8-LINUX: the FAT32 stick is ${dev:-not there}"
mkdir -p /media/HELIXFAT
mount -t vfat -o "utf8,shortname=mixed,$WHO" "$dev" /media/HELIXFAT && echo "HELIX-D8-LINUX: mounted"
sh /usr/share/helix/d8-steps.sh list /media/HELIXFAT fat32
sh /usr/share/helix/d8-steps.sh read64 /media/HELIXFAT linux
sh /usr/share/helix/d8-steps.sh write /media/HELIXFAT
echo "HELIX-D8-LINUX: D8-swap"
dev=$(stick 131072)
echo "HELIX-D8-LINUX: the exFAT stick is ${dev:-not there}"
mkdir -p /media/Memoria
mount -t exfat -o "ro,$WHO" "$dev" /media/Memoria && echo "HELIX-D8-LINUX: mounted"
sh /usr/share/helix/d8-steps.sh list /media/Memoria exfat
echo "HELIX-D8-LINUX: done"
busybox poweroff -f
