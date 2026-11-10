#!/usr/bin/env bash
# Mejora 13 (docs/nucleo.md), S6's Linux side, a dev run, never a pass: Ubuntu's Linux (6.8, from
# the helix-os-work volume, as kernel/linux-bench/boot.sh boots it) in the same emulated machine
# as kernel/m13.sh's boot of Hélix with -smp 4, in the Hélix Live builder container. Its init is
# kernel/m13-linux-init.sh, with BusyBox and linux-check, and after them the tree of the disk an
# earlier kernel/run.sh made (kernel/out/disk.cpio: Ubuntu's sort and its file). It runs what
# Hélix's boot test runs for S2 and S6 (tests_m13.rs), and its lines go to
# kernel/out/m13/linux.log. Cut at M13_TIMEOUT seconds (1200 by default).
#   bash kernel/m13-linux.sh
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
for f in out/disk.cpio out/esp/HELIX/PROGRAMS/busybox out/esp/HELIX/PROGRAMS/linux-check; do
  [ -e "$f" ] || { echo "[m13-linux] there is no kernel/$f: bash kernel/run.sh makes it"; exit 1; }
done
# The init runs thread-cases.rs's first script, as Hélix's boot test does: the same one.
script='/usr/bin/sort --parallel=4 -S 64M /usr/share/helix/lines.txt | /usr/bin/sha256sum'
grep -qF "\"$script\"," thread-cases.rs && grep -qF "SORT=\"$script\"" m13-linux-init.sh || {
  echo "[m13-linux] kernel/m13-linux-init.sh does not run thread-cases.rs's first script"
  exit 1
}
mkdir -p out/m13

MSYS_NO_PATHCONV=1 docker run --rm -e M13_TIMEOUT="${M13_TIMEOUT:-1200}" \
  -v "$HERE/out:/out" -v "$HERE:/k:ro" -v helix-os-work:/work:ro helix-os-builder bash -c '
  KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
  [ -n "$KERNEL" ] || { echo "[m13-linux] no Linux kernel in the helix-os-work volume (bash os/os.sh makes it)"; exit 1; }
  rm -rf /tmp/m13-root && mkdir -p /tmp/m13-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/m13-root/usr/bin/
  python3 /k/d5.py cpio /tmp/m13-root /k/m13-linux-init.sh /tmp/m13.cpio || exit 1
  # Linux reads concatenated cpio archives one after the other: the disk tree goes after.
  gzip -1 -c /out/disk.cpio >> /tmp/m13.cpio
  log=/out/m13/linux.log
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  timeout "$M13_TIMEOUT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -smp 4 -no-reboot \
    -kernel "$KERNEL" -initrd /tmp/m13.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" \
    -display none -vga none -serial file:$log -monitor none
  code=$?
  grep -a "HELIX-M13-LINUX" $log | sed "s/\r//; s/^/  /"
  echo "[m13-linux] QEMU exit $code"
  grep -aq "HELIX-M13-LINUX: done" $log'
