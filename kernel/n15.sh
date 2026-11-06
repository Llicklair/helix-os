#!/usr/bin/env bash
# Hito N15 (docs/nucleo.md): the network, a driver and a stack of Hélix's own outside the kernel,
# with programs of Ubuntu, untouched, on Hélix and on Linux: the same programs, the same network.
# Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel folder at /k
# and the helix-os-work volume at /work, after the disk is made (it has N15's tree,
# kernel/n15-tree.sh, and /out/n15-root is the same tree).
#
# Both machines get QEMU's virtio-net on its user network: the guest is 10.0.2.15 by DHCP, and
# reaches the container's own services at 10.0.2.2; the guest's port 8080 is the container's
# 127.0.0.1:18080; everything on the wire is recorded (filter-dump, /tmp/n15-<system>.pcap). For
# each, kernel/n15.py serve is the machine outside: HTTP on port 8000 and DNS on port 53, the
# serial log watched (the host's times of its lines, and how far the capture had got), and R4's
# clients.
# 1. Hélix: the sealed disk and kernel, with the boot file n15.boot (the kernel's boot test of
#    N15), 2 GiB.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, 2 GiB, its init
#    kernel/n15-init.sh, with the same tree (/out/n15-root).
# 3. n15.py judge: R2, R3, R4, R5 and R8; and the Hélix boot's own checks have to pass.
#   bash /k/n15.sh                    (N15_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n15
LIMIT=${N15_TIMEOUT:-1800}
fail=0
bad() {
  echo "[n15] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
# The network card and its network, the same for both; the capture in the container's own /tmp,
# so that writing it does not slow the network down.
net() {
  NET=(-netdev "user,id=n0,hostfwd=tcp:127.0.0.1:18080-10.0.2.15:8080"
    -device virtio-net-pci,netdev=n0,disable-legacy=on,mac=52:54:00:12:34:56
    -object "filter-dump,id=f0,netdev=n0,file=/tmp/n15-$1.pcap,maxlen=600")
}
# The machine outside, for system $1, until stop.
serve() {
  rm -f "/tmp/n15-$1.log" "/tmp/n15-$1.pcap" "/tmp/n15-$1.json" "/tmp/n15-$1-serve.log"
  python3 /k/n15.py serve "$1" "/tmp/n15-$1.log" "/tmp/n15-$1.pcap" "/tmp/n15-$1.json" > "/tmp/n15-$1-serve.log" 2>&1 &
  server=$!
  for _ in $(seq 100); do
    grep -q "listening" "/tmp/n15-$1-serve.log" && return 0
    kill -0 "$server" 2> /dev/null || break
    sleep 0.1
  done
  cat "/tmp/n15-$1-serve.log"
  bad "the machine outside did not start for $1"
  return 1
}
stop() {
  kill "$server" 2> /dev/null
  wait "$server"
  sed "s/^/  [outside] /" "/tmp/n15-$1-serve.log"
  cp "/tmp/n15-$1.log" "/tmp/n15-$1.json" "/tmp/n15-$1-serve.log" "$OUT/" 2> /dev/null
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/n15.boot"
net helix
if serve helix; then
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE n15h) \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on "${NET[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:/tmp/n15-helix.log -monitor none
  code=$?
  stop helix
  grep -a "HELIX-\|^N15" /tmp/n15-helix.log | sed "s/\r//; s/^/  /"
  echo "[n15] Hélix's boot: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" /tmp/n15-helix.log; then
    bad "Hélix's boot did not pass"
  fi
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  bad "no Linux kernel in the helix-os-work volume (bash os/os.sh makes one): not compared"
elif [ ! -d "$OUT/n15-root" ]; then
  bad "no $OUT/n15-root (kernel/run.sh makes it with the disk): not compared"
else
  python3 /k/n15.py cpio "$OUT/n15-root" /k/n15-init.sh /tmp/n15.cpio || exit 1
  net linux
  if serve linux; then
    # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10). Without IPv6, which Hélix
    # has not got (N15 does not cover it): Linux would say its own on the wire, unasked.
    # shellcheck disable=SC2046
    timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE n15l) \
      -kernel "$KERNEL" -initrd /tmp/n15.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 ipv6.disable=1" \
      "${NET[@]}" -display none -vga std -serial file:/tmp/n15-linux.log -monitor none
    stop linux
    grep -a "HELIX-N15-LINUX\|^N15\|^udhcpc" /tmp/n15-linux.log | sed "s/\r//; s/^/  /"
    grep -aq "HELIX-N15-LINUX: done" /tmp/n15-linux.log || bad "Linux's boot did not end its steps"
  fi
fi

# 3. What the host judges.
python3 /k/n15.py judge /tmp/n15-helix.log /tmp/n15-helix.json /tmp/n15-helix.pcap \
  /tmp/n15-linux.log /tmp/n15-linux.json /tmp/n15-linux.pcap | tee "$OUT/n15-judge.log"
[ "${PIPESTATUS[0]}" = 0 ] || bad "R2, R3, R4, R5 or R8: not met"
# The captures, last: they are large, and /out is the host's folder.
cp /tmp/n15-helix.pcap /tmp/n15-linux.pcap "$OUT/" 2> /dev/null
[ "$fail" = 0 ]
