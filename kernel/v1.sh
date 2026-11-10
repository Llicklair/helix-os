#!/usr/bin/env bash
# ampliacion.md, V1: /home on a data volume of its own, kept across boots, on Hélix and on Linux.
# Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel folder at /k
# and the helix-os-work volume at /work, after the disk is made.
#
# 1. The host makes home.img, an empty data volume in helixfs version 3 (as an installer would).
# 2. Hélix boots three times in a row (V1 to V3) with the sealed disk, read-only, and home.img
#    on a second virtio-blk, with the boot file v1.boot saying which boot it is (tests_v1.rs).
#    After each boot the host reads home.img with its own code (helixfs.py --check --tree): it
#    has to be good, and have what the boot said it ended with. Each boot has to start with
#    what the one before ended with. The sealed disk has to be the same after the three.
# 3. Linux: the same three boots with /home on a second disk in ext4, its init kernel/v1-init.sh;
#    each boot's lines "V1 ..." the same as Hélix's.
#   bash /k/v1.sh                     (V1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-v1
HOME_IMG=/tmp/home.img
LIMIT=${V1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[v1] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. The data volume.
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 || exit 1
sealed_before=$(sha256sum < "$OUT/disk.img")

# 2. Hélix, three boots of one data volume.
for n in 1 2 3; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$n" > "$ESP/HELIX/PROGRAMS/v1.boot"
  rm -f "$OUT/v1-serial-$n.log"
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE v1h) \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/v1-serial-$n.log -monitor none
  code=$?
  grep -a "HELIX-KERNEL: V1\|HELIX-KERNEL: disk\|^V1 " "$OUT/v1-serial-$n.log" | sed "s/\r//; s/^/  /"
  echo "[v1] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/v1-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
  # What the host finds in the data volume, with its own code.
  rm -rf /tmp/v1tree && mkdir /tmp/v1tree
  if python3 /k/helixfs.py --check "$HOME_IMG" --tree /tmp/v1tree > /tmp/v1check; then
    sed "s/^/  [host] /" /tmp/v1check
  else
    bad "after boot $n, the host says the data volume is not good: $(cat /tmp/v1check)"
  fi
  python3 /k/v1.py host /tmp/v1tree > /tmp/v1-host-$n
  python3 /k/v1.py lines "$OUT/v1-serial-$n.log" "V1 end:" > /tmp/v1-said-$n
  if [ -s /tmp/v1-said-$n ] && diff /tmp/v1-said-$n /tmp/v1-host-$n > /tmp/v1-diff; then
    echo "[v1] after boot $n, the host finds what Hélix said it ended with ($(wc -l < /tmp/v1-host-$n) lines)"
  else
    bad "after boot $n, the host finds otherwise than Hélix said:"
    sed "s/^/  /" /tmp/v1-diff
  fi
  if [ "$n" -gt 1 ]; then
    python3 /k/v1.py chain "$OUT/v1-serial-$((n - 1)).log" "$OUT/v1-serial-$n.log" || bad "boot $n did not start with what boot $((n - 1)) ended with"
  fi
done
[ "$(sha256sum < "$OUT/disk.img")" = "$sealed_before" ] && echo "[v1] the sealed disk, the same after the three boots" ||
  bad "the sealed disk changed"

# 3. Linux, three boots of one ext4 /home.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  bad "no Linux kernel in the helix-os-work volume (bash os/os.sh makes it): not compared"
else
  rm -rf /tmp/v1-root && mkdir -p /tmp/v1-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/v1-root/usr/bin/
  python3 /k/d5.py cpio /tmp/v1-root /k/v1-init.sh /tmp/v1.cpio || exit 1
  rm -f /tmp/home-linux.img && truncate -s 64M /tmp/home-linux.img && mkfs.ext4 -q -F /tmp/home-linux.img || exit 1
  for n in 1 2 3; do
    rm -f "$OUT/v1-linux-$n.log"
    # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
    # shellcheck disable=SC2046
    timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE v1l) \
      -kernel "$KERNEL" -initrd /tmp/v1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 v1=$n" \
      -drive if=none,id=home,format=raw,file=/tmp/home-linux.img -device virtio-blk-pci,drive=home \
      -display none -vga std -serial file:$OUT/v1-linux-$n.log -monitor none
    grep -a "HELIX-V1-LINUX" "$OUT/v1-linux-$n.log" | sed "s/\r//; s/^/  /"
    grep -aq "HELIX-V1-LINUX: done" "$OUT/v1-linux-$n.log" || bad "Linux's boot $n did not end its steps"
    python3 /k/v1.py compare "$OUT/v1-serial-$n.log" "$OUT/v1-linux-$n.log" || bad "boot $n: not the same as Linux"
  done
fi
[ "$fail" = 0 ]
