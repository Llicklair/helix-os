#!/usr/bin/env bash
# ampliacion.md, R1: the network as a service, on Hélix and on Linux, on QEMU's user network
# (DHCP gives 10.0.2.15, the router is 10.0.2.2 and the DNS 10.0.2.3) with a virtio-net card,
# net0, whose cable r1.py pulls by QMP. Runs inside the Hélix Live builder container, with
# kernel/out at /out, the kernel folder at /k and the helix-os-work volume at /work, after the
# disk is made.
#
# 1. Hélix, two boots of one data volume (V1), with the boot file r1.boot saying which
#    (tests_r1.rs), and the virtio keyboard for the person's console: in boot 1 the person turns
#    the network on and the cable goes out and in; boot 2 is on by itself, with the same lines.
# 2. Linux: Ubuntu's 6.8 with BusyBox's udhcpc (kernel/r1-init.sh), the same cable out and in.
# 3. The lines "R1 with", "R1 without" and "R1 again" of both, the same.
#   bash /k/r1.sh                     (R1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-r1
HOME_IMG=/tmp/r1-home.img
LIMIT=${R1_TIMEOUT:-1800}
fail=0
bad() {
  echo "[r1] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
NET=(-netdev user,id=n0 -device virtio-net-pci,netdev=n0,id=net0,disable-legacy=on)

# 1. Hélix.
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 || exit 1
for n in 1 2; do
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$n" > "$ESP/HELIX/PROGRAMS/r1.boot"
  rm -f /tmp/qmp-r1h.sock "$OUT/r1-serial-$n.log"
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE r1h) \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -drive if=none,id=home,format=raw,file=$HOME_IMG \
    -device virtio-blk-pci,drive=home,disable-legacy=on \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on "${NET[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/r1-serial-$n.log -qmp unix:/tmp/qmp-r1h.sock,server=on,wait=off &
  qemu=$!
  python3 /k/r1.py drive /tmp/qmp-r1h.sock "$OUT/r1-serial-$n.log" "$LIMIT" || bad "boot $n: the person or the cable could not do their part"
  wait $qemu
  code=$?
  grep -a "HELIX-KERNEL: R1\|HELIX-R1\|HELIX-NET\|HELIX-PERSON: proposal\|^R1 \|net: the cable" "$OUT/r1-serial-$n.log" | sed "s/\r//; s/^/  /"
  echo "[r1] Hélix's boot $n: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/r1-serial-$n.log"; then
    bad "Hélix's boot $n did not pass"
  fi
done
python3 /k/r1.py same "$OUT/r1-serial-2.log" boot2 with > /dev/null 2>&1 || true
# Boot 2's lines, against boot 1's with the cable.
grep -a "^R1 with " "$OUT/r1-serial-1.log" | tr -d "\r" | sed "s/^R1 with /R1 /" > /tmp/r1-with
grep -a "^R1 boot2 " "$OUT/r1-serial-2.log" | tr -d "\r" | sed "s/^R1 boot2 /R1 /" > /tmp/r1-boot2
if [ -s /tmp/r1-with ] && diff /tmp/r1-with /tmp/r1-boot2 > /tmp/r1-diff; then
  echo "[r1] boot 2, on by itself: the same $(wc -l < /tmp/r1-with) lines as boot 1 with the cable"
else
  bad "boot 2's lines are not boot 1's:"
  sed "s/^/  /" /tmp/r1-diff
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  bad "no Linux kernel in the helix-os-work volume (bash os/os.sh makes it): not compared"
else
  rm -rf /tmp/r1-root && mkdir -p /tmp/r1-root/usr/bin
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/r1-root/usr/bin/
  python3 /k/d5.py cpio /tmp/r1-root /k/r1-init.sh /tmp/r1.cpio || exit 1
  rm -f /tmp/qmp-r1l.sock "$OUT/r1-linux.log"
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE r1l) \
    -kernel "$KERNEL" -initrd /tmp/r1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" "${NET[@]}" \
    -display none -vga std -serial file:$OUT/r1-linux.log -qmp unix:/tmp/qmp-r1l.sock,server=on,wait=off &
  qemu=$!
  python3 /k/r1.py drive /tmp/qmp-r1l.sock "$OUT/r1-linux.log" "$LIMIT" || bad "Linux: the cable could not be pulled"
  wait $qemu
  grep -a "HELIX-R1-LINUX" "$OUT/r1-linux.log" | sed "s/\r//; s/^/  /"
  grep -aq "HELIX-R1-LINUX: done" "$OUT/r1-linux.log" || bad "Linux's boot did not end its steps"

  # 3. The same on both.
  python3 /k/r1.py compare "$OUT/r1-serial-1.log" "$OUT/r1-linux.log" || bad "not the same as Linux"
fi
[ "$fail" = 0 ]
