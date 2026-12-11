#!/bin/sh
# Mejora 13 (docs/nucleo.md), S6: the init of kernel/m13-linux.sh's Linux, Ubuntu's 6.8 in the
# same emulated machine as kernel/m13.sh's boot of Hélix with -smp 4. The same programs, in the
# same order, as Hélix's boot test (tests_m13.rs): linux-check calc with 4 threads on the first
# 1, 2 and 4 CPUs; N8's case 1 (Ubuntu's sort --parallel=4, thread-cases.rs's first script) as it
# is, then under linux-check pin on the first 1, 2 and 4 CPUs.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
echo "HELIX-M13-LINUX: Linux $(busybox uname -r), CPUs online $(busybox cat /sys/devices/system/cpu/online), possible $(busybox cat /sys/devices/system/cpu/possible)"
for n in 1 2 4; do
  echo "HELIX-M13-LINUX: $(busybox env -i HOME=/ PATH=/bin /usr/bin/linux-check calc 4 $n)"
done
SORT="/usr/bin/sort --parallel=4 -S 64M /usr/share/helix/lines.txt | /usr/bin/sha256sum"
echo "HELIX-M13-LINUX: sort as it is wrote $(busybox env -i HOME=/ PATH=/bin /bin/sh -c "$SORT")"
for n in 1 2 4; do
  out=$(busybox env -i HOME=/ PATH=/bin /usr/bin/linux-check pin $n /bin/sh -c "$SORT" 2> /tmp/pin)
  echo "HELIX-M13-LINUX: $(busybox cat /tmp/pin); it wrote $out"
done
echo "HELIX-M13-LINUX: done"
busybox poweroff -f
