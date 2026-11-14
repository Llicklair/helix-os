#!/bin/sh
# ampliacion.md, H1: the init of kernel/h1.sh's Linux, Ubuntu's 6.8 booted with OVMF, as Linux is
# the yardstick. It loads ALSA's core, snd-hda-intel and the generic codec driver, makes the same
# WAV as Hélix's boot (linux-check onda h1), and plays it with aplay on the card's first device,
# without plugins (hw:0,0). It says what Linux read of the codec, to set beside what hda read.
export PATH=/usr/bin:/bin
export LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mount -t tmpfs tmp /tmp
for m in soundcore snd snd-timer snd-pcm snd-hwdep snd-hda-core snd-hda-codec snd-intel-sdw-acpi snd-intel-dspcfg \
  snd-hda-codec-generic snd-hda-intel; do
  linux-check modulo "/$m.ko.zst"
done
# snd-hda-intel probes its codecs after it is loaded: the device appears then.
i=0
while [ ! -e /dev/snd/pcmC0D0p ] && [ $i -lt 300 ]; do
  busybox sleep 0.1
  i=$((i + 1))
done
echo "HELIX-H1-LINUX: sound devices $(busybox ls /dev/snd 2> /dev/null | busybox tr '\n' ' ')"
busybox sed "s/^/HELIX-H1-LINUX: card: /" /proc/asound/cards
busybox sed "s/^/HELIX-H1-LINUX: codec: /" "/proc/asound/card0/codec#0" 2> /dev/null
linux-check onda h1 /tmp/h1.wav
aplay -D hw:0,0 /tmp/h1.wav > /tmp/aplay.log 2>&1
a=$?
busybox sed "s/^/HELIX-H1-LINUX: aplay: /" /tmp/aplay.log
echo "HELIX-H1-LINUX: aplay ended with $a"
echo "HELIX-H1-LINUX: done"
busybox poweroff -f
