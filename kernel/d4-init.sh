#!/bin/sh
# ampliacion.md, D4: the init of kernel/d4.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It loads ALSA's core and virtio_snd and runs the same program as Hélix's boot,
# linux-check sonido, which waits for /dev/snd/pcmC0D0p.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
for m in soundcore snd snd-timer snd-pcm virtio_snd; do
  linux-check modulo "/$m.ko.zst"
done
echo "HELIX-D4-LINUX: sound devices $(busybox ls /dev/snd 2> /dev/null | busybox tr '\n' ' ')"
linux-check sonido
echo "HELIX-D4-LINUX: done"
busybox poweroff -f
