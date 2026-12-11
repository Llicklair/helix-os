#!/usr/bin/env bash
# Mejora 14 (docs/nucleo.md), P5 in QEMU (P7): the internal disks' drivers that only read,
# `nvme-read` and `ahci-read`, with the models QEMU emulates of the PC's: two NVMe controllers
# (one with blocks of 512 bytes, as the SN770's, one with blocks of 4096) and q35's ICH9 AHCI
# with two disks besides the boot disk (on its port 0); and, on the way to P2 and P3, qemu-xhci
# with a USB stick (kernel/stick.py, with disk.img as its second partition) and a USB keyboard,
# which this boot does not use yet. Runs inside the Hélix Live builder
# container, after the disk is made, with kernel/out at /out and the kernel folder at /k.
# The disks are random bytes. The kernel tests only them (the boot file m14-disks.boot,
# tests_m14.rs). Then the host says whether each disk's first MiB has the SHA-256 the kernel
# said, and whether each image is still what it was before the boot, byte for byte. QEMU's
# ide-hd takes no read-only drive, so that is how "only read" is seen here.
#   bash /k/m14.sh
set -uo pipefail
OUT=/out
ESP=/tmp/esp-m14
fail=0
bad() {
  echo "[m14] $*"
  fail=1
}

images="nvme-512 nvme-4096 sata-1 sata-2"
for name in $images; do
  head -c 96M /dev/urandom > "/tmp/m14-$name.img"
  sha256sum < "/tmp/m14-$name.img" | cut -d' ' -f1 > "/tmp/m14-$name.whole"
  head -c 1048576 "/tmp/m14-$name.img" | sha256sum | cut -d' ' -f1 > "/tmp/m14-$name.first"
done
# The stick (kernel/stick.py): an empty first partition here (QEMU boots from the folder), the
# helixfs disk, and the results partition, FAT with its results file (kernel/results-image.sh).
bash /k/results-image.sh /tmp/m14-results.img 16 || { echo "[m14] the results partition was not made"; exit 1; }
python3 /k/stick.py /tmp/m14-stick.img --boot 4 --disk "$OUT/disk.img" --results /tmp/m14-results.img || { echo "[m14] the stick was not made"; exit 1; }
stick_disk=$(sha256sum < "$OUT/disk.img" | cut -d' ' -f1)
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/m14-disks.boot"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m14.fd
timeout 900 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/tmp/vars-m14.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=n0,format=raw,file=/tmp/m14-nvme-512.img \
  -device nvme,drive=n0,serial=helix-m14-0 \
  -drive if=none,id=n1,format=raw,file=/tmp/m14-nvme-4096.img \
  -device nvme,drive=n1,serial=helix-m14-1,logical_block_size=4096,physical_block_size=4096 \
  -drive if=none,id=s1,format=raw,file=/tmp/m14-sata-1.img -device ide-hd,drive=s1,bus=ide.1 \
  -drive if=none,id=s2,format=raw,file=/tmp/m14-sata-2.img -device ide-hd,drive=s2,bus=ide.2 \
  -device qemu-xhci,id=usb -drive if=none,id=stick,format=raw,file=/tmp/m14-stick.img \
  -device usb-storage,bus=usb.0,drive=stick -device usb-kbd,bus=usb.0 \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/m14-serial.log -monitor none
code=$?
grep -a "HELIX-\|^nvme-read\|^ahci-read" "$OUT/m14-serial.log" | sed "s/\r//; s/^/  /" | cut -c1-400
echo "[m14] the boot of the internal disks: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/m14-serial.log"; then
  bad "P5: the boot of the internal disks did not pass"
fi

# What the kernel said of each disk, against the host. The boot disk (AHCI port 0, QEMU's view
# of a folder) is the fifth: its hash is not the host's to know.
said=$(grep -a "^HELIX-KERNEL: M14.5 " "$OUT/m14-serial.log" | grep -ao "first MiB SHA-256 [0-9a-f]*" | cut -d' ' -f4)
[ "$(echo "$said" | grep -c .)" = 5 ] || bad "P5: the kernel said $(echo "$said" | grep -c .) disks, not 5"
for name in $images; do
  first=$(cat "/tmp/m14-$name.first")
  if echo "$said" | grep -qx "$first"; then
    echo "[m14] P5: $name: its first MiB as the host reads it, SHA-256 $first"
  else
    bad "P5: $name: the kernel did not say its first MiB's SHA-256, $first"
  fi
  if [ "$(sha256sum < "/tmp/m14-$name.img" | cut -d' ' -f1)" = "$(cat "/tmp/m14-$name.whole")" ]; then
    echo "[m14] P5: $name: the whole image is as it was before the boot"
  else
    bad "P5: $name: the image changed"
  fi
done

# P3 in QEMU: a normal boot whose system's disk is the stick's second partition, through xhci
# (the boot file stick.boot; no virtio-blk), and N5, N6 and N11 on it as on virtio-blk. P2 in
# QEMU: all the kernel said, in the results file on the stick's third partition. The stick
# must be the same after it but for that file: the disk is sealed, and only read.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/stick.boot"
read -r results_at results_capacity stick_before < <(python3 /k/results.py where /tmp/m14-stick.img) || exit 1
echo "[m14] the results file: at byte $results_at of the stick, $results_capacity bytes"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m14.fd
rm -f /tmp/qmp-m14.sock "$OUT/m14-stick-serial.log"
timeout "${BOOT_TIMEOUT:-3600}" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/tmp/vars-m14.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -device qemu-xhci,id=usb -drive if=none,id=stick,format=raw,file=/tmp/m14-stick.img \
  -device usb-storage,bus=usb.0,drive=stick -device usb-kbd,bus=usb.0,id=kbd0 \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/m14-stick-serial.log -monitor none \
  -qmp unix:/tmp/qmp-m14.sock,server=on,wait=off &
qemu=$!
# P4: when the screen asks for the phrase, it is typed on the USB keyboard (kernel/m14.py).
python3 /k/m14.py type /tmp/qmp-m14.sock "$OUT/m14-stick-serial.log" "hola desde helix" || bad "P4: the phrase was not typed"
wait $qemu
code=$?
grep -a "HELIX-KERNEL: disk\|HELIX-KERNEL: N5\|HELIX-KERNEL: N6\|HELIX-KERNEL: N11\|HELIX-KERNEL: M14\|HELIX-KERNEL: .*FAIL\|HELIX-TASK xhci" \
  "$OUT/m14-stick-serial.log" | sed "s/\r//; s/^/  /" | cut -c1-300
echo "[m14] the boot from the stick: QEMU exit $code"
# P3 asks for N5, N6 and N11, each on its own; the boot's own verdict is said, not judged here.
if [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" "$OUT/m14-stick-serial.log"; then
  echo "[m14] the boot from the stick: all its checks passed"
else
  echo "[m14] the boot from the stick: not all its checks passed (above), so its verdict is FAIL"
fi
grep -aq "^HELIX-KERNEL: disk: xhci for " "$OUT/m14-stick-serial.log" || bad "P3: the system's disk was not the stick's"
for check in N5.1 N5.2 N5.3 N5.4 N5.5 N5.6 N6.1 N6.2 N6.3 N6.4 N6.5 N6.6 N11.1 N11.4 N11.5 N11.6; do
  grep -aq "^HELIX-KERNEL: $check .*: PASS" "$OUT/m14-stick-serial.log" || bad "P3: $check did not pass"
done
said=$(grep -a "^HELIX-KERNEL: N5.1 " "$OUT/m14-stick-serial.log" | grep -ao "SHA-256 [0-9a-f]*" | head -1 | cut -d' ' -f2)
if [ -n "$said" ] && [ "${stick_disk#"$said"}" != "$stick_disk" ]; then
  echo "[m14] P3: the driver read the stick's second partition, and it is disk.img (SHA-256 $stick_disk)"
else
  bad "P3: the driver's SHA-256 of the disk, \"$said\", is not disk.img's, $stick_disk"
fi
read -r _ _ stick_after < <(python3 /k/results.py where /tmp/m14-stick.img)
if [ "$stick_after" = "$stick_before" ]; then
  echo "[m14] P2, P3: the stick's image is as it was before the boot, but for the results file"
else
  bad "P2, P3: the stick's image changed outside the results file"
fi
# P2: the results file holds what the kernel said, byte for byte as the serial port got it,
# up to its verdict; and the driver said no to each write the kernel asked outside it.
grep -aq "^HELIX-KERNEL: M14.2 .*: PASS" "$OUT/m14-stick-serial.log" || bad "P2: M14.2 did not pass"
# P4: the phrase typed reached a Linux program through /dev/input, as it was.
grep -aq "^HELIX-KERNEL: M14.4 the keyboard: PASS" "$OUT/m14-stick-serial.log" || bad "P4: M14.4 did not pass"
# The file as Windows reads it, through its FAT, is the same run of blocks the driver wrote.
read -r p3_start p3_end < <(python3 /k/results.py third /tmp/m14-stick.img)
dd if=/tmp/m14-stick.img of=/tmp/m14-p3.img bs=512 skip=$((p3_start / 512)) count=$(((p3_end - p3_start) / 512)) status=none
if MTOOLS_SKIP_CHECK=1 mcopy -o -i /tmp/m14-p3.img ::RESULTS.LOG /tmp/m14-results-fat.log 2> /dev/null &&
  cmp -s /tmp/m14-results-fat.log <(tail -c +$((results_at + 1)) /tmp/m14-stick.img | head -c $((results_capacity + 512))); then
  echo "[m14] P2: the results file, read through its FAT, is the blocks the driver wrote"
else
  bad "P2: the results file through its FAT is not the blocks the driver wrote"
fi
if saved=$(python3 /k/results.py read /tmp/m14-stick.img /tmp/m14-saved.log) &&
  same=$(python3 /k/results.py same /tmp/m14-saved.log "$OUT/m14-stick-serial.log"); then
  echo "[m14] P2: the results file: $same"
  cp /tmp/m14-saved.log "$OUT/m14-saved.log"
else
  bad "P2: the results file does not hold what the kernel said (${saved:-0} bytes)"
fi

# The PC's boot, in QEMU (P7): the stick kernel/real.sh writes (kernel/real-stick.sh), and
# nothing else to boot from. The firmware finds the loader on the stick's first partition; the
# kernel then does in one boot what P1 to P6 ask (real.boot, tests_m14.rs), with the same
# internal disks as the first boot, q35's e1000e card (D2's e1000) on QEMU's network, and, for
# P6, N4.1's BusyBox package served from here (10.0.2.2:8000 to the guest) instead of
# archive.ubuntu.com.
deb=$(ls /out/busybox/*.deb | head -1)
deb_sha=$(sha256sum < "$deb" | cut -d' ' -f1)
rm -rf /tmp/m14-www && mkdir -p /tmp/m14-www && cp "$deb" /tmp/m14-www/
python3 -m http.server 8000 --bind 127.0.0.1 --directory /tmp/m14-www > /tmp/m14-www.log 2>&1 &
www=$!
bash /k/real-stick.sh /tmp/m14-real.img "fetch http://10.0.2.2:8000/$(basename "$deb") $deb_sha" ||
  { echo "[m14] the PC's stick was not made"; exit 1; }
read -r _ _ real_before < <(python3 /k/results.py where /tmp/m14-real.img) || exit 1
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m14.fd
rm -f /tmp/qmp-m14.sock "$OUT/m14-real-serial.log"
timeout "${BOOT_TIMEOUT:-3600}" qemu-system-x86_64 -machine q35 -cpu max -smp 4 -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/tmp/vars-m14.fd \
  -drive if=none,id=n0,format=raw,file=/tmp/m14-nvme-512.img \
  -device nvme,drive=n0,serial=helix-m14-0 \
  -drive if=none,id=n1,format=raw,file=/tmp/m14-nvme-4096.img \
  -device nvme,drive=n1,serial=helix-m14-1,logical_block_size=4096,physical_block_size=4096 \
  -drive if=none,id=s1,format=raw,file=/tmp/m14-sata-1.img -device ide-hd,drive=s1,bus=ide.1 \
  -drive if=none,id=s2,format=raw,file=/tmp/m14-sata-2.img -device ide-hd,drive=s2,bus=ide.2 \
  -device qemu-xhci,id=usb -drive if=none,id=stick,format=raw,file=/tmp/m14-real.img \
  -device usb-storage,bus=usb.0,drive=stick,bootindex=0 -device usb-kbd,bus=usb.0 \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/m14-real-serial.log -monitor none \
  -qmp unix:/tmp/qmp-m14.sock,server=on,wait=off &
qemu=$!
python3 /k/m14.py type /tmp/qmp-m14.sock "$OUT/m14-real-serial.log" "hola desde helix" ||
  bad "the PC's boot, P4: the phrase was not typed"
wait $qemu
code=$?
kill $www 2> /dev/null
grep -a "HELIX-KERNEL: M14\|HELIX-KERNEL: .*FAIL\|HELIX-KERNEL: disk:\|HELIX-TASK e1000\|^log:" \
  "$OUT/m14-real-serial.log" | sed "s/\r//; s/^/  /" | cut -c1-400
echo "[m14] the PC's boot: QEMU exit $code"
if [ "$code" = 33 ] && grep -aq "^HELIX-KERNEL: PASS" "$OUT/m14-real-serial.log"; then
  echo "[m14] the PC's boot: all its checks passed"
else
  bad "the PC's boot: not all its checks passed"
fi
for check in M14.2 M14.4 M14.5 M14.6; do
  grep -aq "^HELIX-KERNEL: $check .*: PASS" "$OUT/m14-real-serial.log" || bad "the PC's boot: $check did not pass"
done
said=$(grep -a "^HELIX-KERNEL: M14.5 " "$OUT/m14-real-serial.log" | grep -ao "first MiB SHA-256 [0-9a-f]*" | cut -d' ' -f4)
for name in $images; do
  echo "$said" | grep -qx "$(cat "/tmp/m14-$name.first")" || bad "the PC's boot, P5: $name's first MiB not said"
  [ "$(sha256sum < "/tmp/m14-$name.img" | cut -d' ' -f1)" = "$(cat "/tmp/m14-$name.whole")" ] ||
    bad "the PC's boot, P5: $name changed"
done
read -r _ _ real_after < <(python3 /k/results.py where /tmp/m14-real.img)
[ "$real_after" = "$real_before" ] || bad "the PC's boot: the stick changed outside the results file"
if python3 /k/results.py read /tmp/m14-real.img /tmp/m14-real-saved.log > /dev/null &&
  same=$(python3 /k/results.py same /tmp/m14-real-saved.log "$OUT/m14-real-serial.log"); then
  echo "[m14] the PC's boot, P2: the results file: $same"
  cp /tmp/m14-real-saved.log "$OUT/m14-real-saved.log"
else
  bad "the PC's boot, P2: the results file does not hold what the kernel said"
fi
[ "$fail" = 0 ]
