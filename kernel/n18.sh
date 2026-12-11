#!/usr/bin/env bash
# Hito N18 (docs/nucleo.md): the unification. Runs inside the Hélix Live builder container, with
# kernel/out at /out and the kernel folder at /k, after kernel/run.sh made the disk with ONLY=N18
# (8139cp.ko, netkvm.sys, curl.exe and n18-steps.sh on it). Two boots of the sealed disk with the
# boot file n18.boot (tests_n18.rs), each with two cards: QEMU's RTL8139 on a user network of
# 10.0.2.0/24 and its virtio-net (modern only, without the guest's TSO, as N17) on one of
# 10.0.3.0/24; the machine outside is this container, 10.0.2.2 and 10.0.3.2, whose HTTP server on
# port 8000 serves one file of 64 MiB (n18.py file). Each card's wire is recorded (filter-dump).
# 1. The boot of N18.1 to N18.4: the kernel's verdicts, and n18.py judge on the host (N18.2: every
#    download the file served, each by its own card's wire; the two at once overlapping).
# 2. N18.5: the same disk with a byte of 8139cp.ko changed (helixfs.py --tamper, as N11's T1),
#    n18.boot `sealed`: that driver does not load and the virtio-net's card works.
# 3. N18.7: Linux, Ubuntu's 6.8.0-155 (the package of kernel/run.sh's N16), in the same machine with
#    the same two cards and the same steps (kernel/n18-init.sh): the times side by side.
#   bash /k/n18.sh                    (N18_TIMEOUT: each boot cut at so many seconds, 5400)
set -uo pipefail
OUT=/out
LIMIT=${N18_TIMEOUT:-5400}
fail=0
bad() {
  echo "[n18] $*"
  fail=1
}
WWW=/tmp/n18-www
mkdir -p "$WWW"
SUM=$(python3 /k/n18.py file "$WWW/file64")
echo "[n18] the file served: 64 MiB, SHA-256 $SUM"
python3 -m http.server 8000 --bind 127.0.0.1 --directory "$WWW" > /tmp/n18-http.log 2>&1 &
server=$!
sleep 1

# One boot: $1 its name, $2 what n18.boot says, $3 the disk.
boot() {
  local esp=/tmp/esp-n18-$1
  rm -rf "$esp" && cp -r "$OUT/esp" "$esp" && rm -f "$esp/HELIX/PROGRAMS/only"
  echo "$2" > "$esp/HELIX/PROGRAMS/n18.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-n18-$1.fd"
  rm -f "/tmp/n18-$1-rtl8139.pcap" "/tmp/n18-$1-virtio.pcap" "$OUT/n18-$1-serial.log"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive "if=pflash,format=raw,file=/tmp/vars-n18-$1.fd" \
    -drive "format=raw,file=fat:rw:$esp" \
    -drive "if=none,id=disk,format=raw,readonly=on,file=$3" \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -netdev user,id=n0,net=10.0.2.0/24 -device rtl8139,netdev=n0,mac=52:54:00:12:34:56 \
    -object "filter-dump,id=f0,netdev=n0,file=/tmp/n18-$1-rtl8139.pcap,maxlen=128" \
    -netdev user,id=n1,net=10.0.3.0/24 \
    -device virtio-net-pci,netdev=n1,disable-legacy=on,romfile=,guest_tso4=off,guest_tso6=off,mac=52:54:00:12:34:57 \
    -object "filter-dump,id=f1,netdev=n1,file=/tmp/n18-$1-virtio.pcap,maxlen=128" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial "file:$OUT/n18-$1-serial.log" -monitor none
  code=$?
  grep -a "HELIX-KERNEL: N18\|HELIX-N18\|^N18\|HELIX-KERNEL: net\|HELIX-TASK net:\|PANIC\|panicked" "$OUT/n18-$1-serial.log" \
    | sed "s/\r//; s/^/  /"
  echo "[n18] boot $1: QEMU exit $code"
}
said() { grep -aq "$2" "$OUT/n18-$1-serial.log"; }

# 1. The two drivers, the two programs, the law and the immune system.
boot unified 1 "$OUT/disk.img"
for c in "N18.1 the two drivers at once" "N18.2 the two programs at once, unmodified" "N18.3 the same law" \
  "N18.4 the same immune system"; do
  said unified "$c: PASS" || bad "${c%% *}: the kernel did not say PASS"
done
python3 /k/n18.py judge "$OUT/n18-unified-serial.log" "$SUM" /tmp/n18-unified-rtl8139.pcap /tmp/n18-unified-virtio.pcap \
  || bad "N18.2: what the host sees is not right"

# 2. N18.5: a byte of 8139cp.ko changed on the disk.
if python3 /k/helixfs.py "$OUT/disk.img" --tamper /tmp/n18-sealed.img --path /usr/lib/helix/linux/8139cp.ko; then
  boot sealed sealed /tmp/n18-sealed.img
  said sealed "N18.5 sealed: PASS" || bad "N18.5: the kernel did not say PASS"
else
  bad "N18.5: no disk with 8139cp.ko changed"
fi
rm -f /tmp/n18-sealed.img

# 3. N18.7: Linux. Its tree: the disk's (disk.cpio) and, over it, n18-init.sh, curl.exe, the steps,
# 8139cp.ko and mii.ko out of the same package Hélix's comes from, and the Kerberos libraries.
if [ -f "$OUT/n16/${N16_IMAGE_DEB:-none}" ] && [ -f "$OUT/n16/${N16_DEB:-none}" ] && [ -f "$OUT/disk.cpio" ]; then
  R=/tmp/n18-linux
  rm -rf "$R" && mkdir -p "$R/lib/n18-modules" "$R/usr/share/helix/n18" "$R/usr/lib/x86_64-linux-gnu"
  dpkg-deb --fsys-tarfile "$OUT/n16/$N16_IMAGE_DEB" | tar -xO ./boot/vmlinuz-6.8.0-155-generic > /tmp/vmlinuz-155
  for m in net/mii net/ethernet/realtek/8139cp; do
    dpkg-deb --fsys-tarfile "$OUT/n16/$N16_DEB" | tar -xO "./lib/modules/6.8.0-155-generic/kernel/drivers/$m.ko.zst" \
      | zstd -dc > "$R/lib/n18-modules/$(basename $m).ko"
  done
  cp "$OUT/n18/curl.exe" "$R/usr/share/helix/n18/curl.exe"
  cp /k/n18-steps.sh "$R/usr/share/helix/n18-steps.sh"
  cp -a "$OUT"/n13-root/usr/lib/x86_64-linux-gnu/lib{gssapi_krb5,krb5,k5crypto,krb5support,com_err,keyutils}.so* \
    "$R/usr/lib/x86_64-linux-gnu/"
  python3 /k/n15.py cpio "$R" /k/n18-init.sh /tmp/n18-extra.cpio > /dev/null
  # The plain archive first: Linux takes one only at a multiple of 4 bytes, and a gzip stream's
  # length is not (the first try: "invalid magic at start of compressed archive").
  { cat /tmp/n18-extra.cpio; gzip -1 -c "$OUT/disk.cpio"; } > /tmp/n18-linux.cpio
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-n18-linux.fd
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=/tmp/vars-n18-linux.fd \
    -kernel /tmp/vmlinuz-155 -initrd /tmp/n18-linux.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1 ipv6.disable=1" \
    -netdev user,id=n0,net=10.0.2.0/24 -device rtl8139,netdev=n0,mac=52:54:00:12:34:56 \
    -object "filter-dump,id=f0,netdev=n0,file=/tmp/n18-linux-rtl8139.pcap,maxlen=128" \
    -netdev user,id=n1,net=10.0.3.0/24 \
    -device virtio-net-pci,netdev=n1,disable-legacy=on,romfile=,guest_tso4=off,guest_tso6=off,mac=52:54:00:12:34:57 \
    -object "filter-dump,id=f1,netdev=n1,file=/tmp/n18-linux-virtio.pcap,maxlen=128" \
    -display none -vga std -serial "file:$OUT/n18-linux-serial.log" -monitor none
  echo "[n18] Linux's boot: QEMU exit $?"
  grep -a "HELIX-N18-LINUX\|^N18" "$OUT/n18-linux-serial.log" | sed "s/\r//; s/^/  /"
  python3 /k/n18.py judge "$OUT/n18-linux-serial.log" "$SUM" /tmp/n18-linux-rtl8139.pcap /tmp/n18-linux-virtio.pcap \
    || bad "N18.7: Linux's downloads are not right"
  python3 /k/n18.py compare "$OUT/n18-unified-serial.log" "$OUT/n18-linux-serial.log"
else
  bad "N18.7: no Linux 6.8.0-155 or no disk.cpio: not compared"
fi
kill "$server" 2> /dev/null
[ "$fail" = 0 ] && echo "[n18] the unification: two foreign drivers and two programs at once, each by its own card"
[ "$fail" = 0 ]
