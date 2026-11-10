#!/bin/sh
# ampliacion.md, V1: the init of kernel/v1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick: /home on a second disk of its own, in ext4 (its virtio_blk and ext4 are in its
# kernel), and the same program as Hélix's boots, linux-check casa, with the boot's number
# (v1=N on the kernel's command line). /home is unmounted at the end, so that all is on the disk.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
busybox mkdir -p /home
boot=$(busybox sed -n "s/.*v1=\([0-9]\).*/\1/p" /proc/cmdline)
busybox mount -t ext4 /dev/vda /home && echo "HELIX-V1-LINUX: /home mounted, boot $boot"
linux-check casa "$boot"
busybox umount /home && echo "HELIX-V1-LINUX: /home unmounted"
echo "HELIX-V1-LINUX: done"
busybox poweroff -f
