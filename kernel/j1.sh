#!/usr/bin/env bash
# ampliacion.md, J1: Hélix's browser, helix-web, on Hélix and on Linux, with the same programs, the
# same pages and the same input. Runs inside the Hélix Live builder container, with kernel/out at
# /out, the kernel folder at /k and the helix-os-work volume at /work, after the disk is made (it
# has the desktop's tree with helix-web, its .desktop and the authorities' bundle, the steps
# /usr/share/helix/j1-steps.sh and the test's authority /usr/share/helix/j1/ca.pem; the test's
# certificates are in /out/j1/pki, kernel/j1-pki.sh).
#
# Both machines get QEMU's user network with a virtio-net card (net0, N15's MAC): DHCP gives
# 10.0.2.15, the router 10.0.2.2 (this container's 127.0.0.1) and the DNS 10.0.2.3, which QEMU
# answers by asking this container's resolver: for this test, j1.py's (nameserver 127.0.0.1 in
# this container's /etc/resolv.conf, put back at the end). Everything on the wire is recorded
# (filter-dump, /tmp/j1-<system>.pcap). kernel/j1.py serve is the machine outside: HTTPS on 443
# (good), 8443 (another name) and 9443 (expired), the DNS, and the serial log watched; j1.py inject
# is the person, by QMP (the keyboard kbd0, the tablet tab0 and, on Hélix, her console).
# 1. Hélix: the sealed disk and kernel, with the boot file j1.boot (tests_j1.rs), 2 GiB, the clock
#    started at a fixed time.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/j1-init.sh,
#    with N13's tree (/out/n13-root, which has helix-web) and J1's files, the same memory, clock
#    and network; without IPv6, which Hélix has not got (Linux would say its own on the wire).
# 3. j1.py judge: J1.1 to J1.4, and the Hélix boot's own checks have to pass.
#   bash /k/j1.sh                    (J1_TIMEOUT: each boot cut at so many seconds, 7200; J1_HELIX_ONLY=1)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-j1
BASE=2026-11-21T10:00:00
LIMIT=${J1_TIMEOUT:-7200}
fail=0
bad() {
  echo "[j1] $*"
  fail=1
}
DEVICES=(-device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on)
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
net() {
  NET=(-netdev user,id=n0 -device virtio-net-pci,netdev=n0,id=net0,disable-legacy=on,mac=52:54:00:12:34:56
    -object "filter-dump,id=f0,netdev=n0,file=/tmp/j1-$1.pcap,maxlen=600")
}
# The machine outside, for system $1, until stop.
serve() {
  rm -f "/tmp/j1-$1.json" "/tmp/j1-$1-serve.log" "/tmp/j1-$1.pcap"
  python3 /k/j1.py serve "$1" "$2" "/tmp/j1-$1.pcap" "/tmp/j1-$1.json" "$OUT/j1/pki" > "/tmp/j1-$1-serve.log" 2>&1 &
  server=$!
  for _ in $(seq 100); do
    grep -q "listening" "/tmp/j1-$1-serve.log" && return 0
    kill -0 "$server" 2> /dev/null || break
    sleep 0.1
  done
  cat "/tmp/j1-$1-serve.log"
  bad "the machine outside did not start for $1"
  return 1
}
stop() {
  kill "$server" 2> /dev/null
  wait "$server"
  sed "s/^/  [outside] /" "/tmp/j1-$1-serve.log"
  cp "/tmp/j1-$1.json" "/tmp/j1-$1-serve.log" "$OUT/" 2> /dev/null
}
# QEMU's DNS asks this container's resolver: j1.py's, only during the test.
cp /etc/resolv.conf /tmp/resolv.conf.j1
echo "nameserver 127.0.0.1" > /etc/resolv.conf
trap 'cat /tmp/resolv.conf.j1 > /etc/resolv.conf' EXIT

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/j1.boot"
rm -f /tmp/qmp-j1h.sock /tmp/j1-helix-*.ppm /tmp/j1-serial.log
net helix
if serve helix /tmp/j1-serial.log; then
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot $(FIRMWARE j1h) \
    -rtc base="$BASE",clock=vm \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
    -device virtio-blk-pci,drive=disk,disable-legacy=on "${DEVICES[@]}" "${NET[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:/tmp/j1-serial.log -qmp unix:/tmp/qmp-j1h.sock,server=on,wait=off &
  qemu=$!
  python3 /k/j1.py inject /tmp/qmp-j1h.sock /tmp/j1-serial.log /tmp/j1-helix "$LIMIT" "$qemu"
  wait $qemu
  code=$?
  stop helix
  cp /tmp/j1-serial.log "$OUT/j1-serial.log"
  grep -a "HELIX-\|^J1 shot\|^J1 mark" /tmp/j1-serial.log | grep -av "HELIX-TASK" | sed "s/\r//; s/^/  /"
  echo "[j1] Hélix's boot: QEMU exit $code"
  if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" /tmp/j1-serial.log; then
    bad "Hélix's boot did not pass"
  fi
fi
for n in $(seq 10); do cp "/tmp/j1-helix-$n.ppm" "$OUT/j1-helix-$n.ppm" 2> /dev/null; done
if [ "${J1_HELIX_ONLY:-0}" = 1 ]; then
  echo "[j1] Hélix's boot alone (J1_HELIX_ONLY=1): not compared"
  cp /tmp/j1-helix.pcap "$OUT/" 2> /dev/null
  exit 1
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULE=$(ls /work/root/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst 2> /dev/null | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULE" ]; then
  bad "no Linux kernel or virtio_input in the helix-os-work volume (bash os/os.sh makes them): not compared"
elif [ ! -x "$OUT/n13-root/usr/bin/helix-web" ]; then
  bad "N13's tree has no helix-web (kernel/n13-build.sh and n13-tree.sh add it): not compared"
else
  cp "$MODULE" /tmp/virtio_input.ko.zst
  # N13's tree, and what J1 adds to the disk: its steps and the test's authority.
  rm -rf /tmp/j1-root && cp -a "$OUT/n13-root" /tmp/j1-root || exit 1
  install -D -m 0644 /k/j1-steps.sh /tmp/j1-root/usr/share/helix/j1-steps.sh
  install -D -m 0644 "$OUT/j1/pki/ca.pem" /tmp/j1-root/usr/share/helix/j1/ca.pem
  # What comes from /out may have lost its x (Docker Desktop's shared folder, papercuts 2026-11-15).
  chmod 0755 /tmp/j1-root/usr/bin/busybox /tmp/j1-root/usr/bin/linux-check /tmp/j1-root/usr/bin/helix-display \
    /tmp/j1-root/usr/bin/helix-web /tmp/j1-root/usr/bin/helix-kiosk
  python3 /k/n13.py cpio /tmp/j1-root /k/j1-init.sh /tmp/virtio_input.ko.zst /tmp/j1.cpio || exit 1
  # Compressed, as kernel/n13.sh does: uncompressed it does not fit in its 2 GiB.
  gzip -1 -f /tmp/j1.cpio && mv /tmp/j1.cpio.gz /tmp/j1.cpio
  rm -f /tmp/qmp-j1l.sock /tmp/j1-linux-*.ppm /tmp/j1-linux.log
  net linux
  if serve linux /tmp/j1-linux.log; then
    # As kernel/c1.sh boots it: without SMAP, the framebuffer console not deferred and no cursor;
    # and without IPv6, as kernel/n15.sh.
    # shellcheck disable=SC2046
    timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot $(FIRMWARE j1l) \
      -rtc base="$BASE",clock=vm \
      -kernel "$KERNEL" -initrd /tmp/j1.cpio \
      -append "console=ttyS0 quiet loglevel=1 panic=-1 fbcon=nodefer vt.global_cursor_default=0 ipv6.disable=1" \
      "${DEVICES[@]}" "${NET[@]}" \
      -display none -vga std -serial file:/tmp/j1-linux.log -qmp unix:/tmp/qmp-j1l.sock,server=on,wait=off &
    qemu=$!
    python3 /k/j1.py inject /tmp/qmp-j1l.sock /tmp/j1-linux.log /tmp/j1-linux "$LIMIT" "$qemu"
    wait $qemu
    stop linux
    cp /tmp/j1-linux.log "$OUT/j1-linux.log"
    grep -a "HELIX-J1-LINUX\|^J1 shot\|^J1 mark" /tmp/j1-linux.log | sed "s/\r//; s/^/  /"
    grep -aq "HELIX-J1-LINUX: done" /tmp/j1-linux.log || bad "Linux's boot did not end its steps"
  fi
  for n in $(seq 10); do cp "/tmp/j1-linux-$n.ppm" "$OUT/j1-linux-$n.ppm" 2> /dev/null; done
fi

# 3. What the host judges.
python3 /k/j1.py judge /tmp/j1-serial.log /tmp/j1-helix.json /tmp/j1-helix.pcap /tmp/j1-helix \
  /tmp/j1-linux.log /tmp/j1-linux.json /tmp/j1-linux.pcap /tmp/j1-linux | tee "$OUT/j1-judge.log"
[ "${PIPESTATUS[0]}" = 0 ] || bad "J1.1, J1.2, J1.3 or J1.4: not met"
cp /tmp/j1-helix.pcap /tmp/j1-linux.pcap "$OUT/" 2> /dev/null
[ "$fail" = 0 ]
