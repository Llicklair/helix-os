#!/bin/sh
# Not a test: the init of kernel/wakes.sh's Linux (development, lost wakeups), Ubuntu's 6.8 booted
# with OVMF as N13's Linux is. It starts the same desktop as Hélix's boot of wakes.sh
# (/usr/share/helix/desktop.sh), as the user helix, and says on the serial port the desktop's logs
# as they grow, what the quick note keeps when it changes (Z1.3, docs/ampliacion.md) and, every 5 s,
# what has the CPU, each line with the uptime in milliseconds.
export PATH=/usr/bin:/bin
busybox mount -t devtmpfs dev /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sys /sys
busybox mkdir -p /dev/shm && busybox mount -t tmpfs -o mode=1777 shm /dev/shm
busybox chmod 1777 /tmp
busybox ip link set lo up || busybox ifconfig lo 127.0.0.1 up
linux-check modulo /virtio_input.ko.zst
n=0
while [ "$(busybox ls /dev/input 2> /dev/null | busybox grep -c event)" -lt 2 ] && [ "$n" -lt 100 ]; do
  busybox sleep 0.1
  n=$((n + 1))
done
busybox chmod 666 /dev/fb0 /dev/input/event* /dev/tty0 2> /dev/null
# The text console stops drawing on the framebuffer (KDSETMODE, KD_GRAPHICS), as kernel/j1-init.sh
# does: as the user, helix-display's own request gets EPERM, and the console would echo the keys of
# the burst over the screen. Hélix has no console under helix-display.
python3.12 -c 'import fcntl, os; fcntl.ioctl(os.open("/dev/tty1", os.O_RDWR), 0x4B3A, 1)' \
  || echo "WAKES the console still draws"
echo "WAKES ready: Linux"
# The first boot's assistant done, as N13's steps do: the keys are for the quick note.
busybox su -s /bin/sh -c "busybox mkdir -p /tmp/ui && echo '{\"done\": true}' > /tmp/ui/setup.local.json" helix
busybox su -s /bin/sh -c "sh /usr/share/helix/desktop.sh > /tmp/desktop.out 2>&1" helix &
ms() { busybox awk '{ printf "%d", $1 * 1000 }' /proc/uptime; }
said_desktop=0
said_serve=0
said_kiosk=0
said_display=0
relay() {
  eval said=\$said_$2
  total=$(busybox wc -l < "$1" 2> /dev/null || echo 0)
  if [ "$total" -gt "$said" ]; then
    at=$(ms)
    busybox tail -n +$((said + 1)) "$1" | busybox head -n $((total - said)) | while IFS= read -r line; do
      echo "WAKES $at $2: $line"
    done
    eval said_$2=$total
  fi
}
# Z1.3 (docs/ampliacion.md): what the quick note keeps (the shell server's files, one line of JSON),
# said when it changes, as Hélix's kernel says it (wakes.rs); read with the shell's own read and
# expansions, without starting a program each quarter of a second.
note='""'
quick_note() {
  json=
  { IFS= read -r json || :; } 2> /dev/null < /tmp/ui/vfs.local.json
  rest=${json#*\"Nota rápida.txt\": \"}
  if [ "$rest" = "$json" ]; then now='""'; else now="\"${rest%%\"*}\""; fi
  if [ "$now" != "$note" ]; then
    echo "WAKES $(ms) note: $now"
    note=$now
  fi
}
# A quarter of a second, also without starting a program: the shell's read waits on a FIFO that
# nobody writes (opened to read and write, so it never ends), until its time is up.
busybox mkfifo /tmp/wakes-tick
k=0
while true; do
  for q in 1 2 3 4; do
    read -t 0.25 tick <> /tmp/wakes-tick
    quick_note
  done
  relay /tmp/desktop.out desktop
  relay /tmp/desktop-serve.log serve
  relay /tmp/desktop-kiosk.log kiosk
  relay /tmp/desktop-display.log display
  k=$((k + 1))
  if [ $((k % 5)) = 0 ]; then
    at=$(ms)
    # Each thread that has had the CPU for more than a second so far: its time in user and in
    # the kernel, in ticks of 1/100 s (proc(5)), from /proc/PID/task/TID/stat.
    busybox cat /proc/[0-9]*/task/[0-9]*/stat 2> /dev/null | busybox awk -v at="$at" \
      '{ t = $14 + $15; if (t > 100) printf "WAKES %s cpu: thread %s %s user %s kernel %s\n", at, $1, $2, $14, $15 }'
  fi
done
