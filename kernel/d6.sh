#!/usr/bin/env bash
# ampliacion.md, D6: a SATA disk, on q35's AHCI controller. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after the disk is made.
#
# 1. Hélix: the sealed disk and kernel, with the boot file d6.boot (tests_d6.rs), the disk on
#    port 2 of the AHCI controller (the boot partition stays on port 0) and nothing else to keep
#    files on. QEMU does not let an IDE disk be read-only: snapshot=on keeps its writes off the
#    image. The boot runs hito N5 with it. The driver has to say it serves port 2, the disk with
#    helixfs, and that port 0 has a disk too; and the HELIX-DISK lines of N5.3 have to be the
#    same as Linux's (/out/linux.log, from kernel/linux-bench/boot.sh), as kernel/run.sh asks.
# 2. The chain of mejora 7, kernel/m7.sh, with its written disk on the AHCI controller too.
#   bash /k/d6.sh                     (D6_TIMEOUT: the boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-d6
LIMIT=${D6_TIMEOUT:-1800}
fail=0
bad() {
  echo "[d6] $*"
  fail=1
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/d6.boot"
rm -f "$OUT/d6-serial.log"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-d6.fd
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/tmp/vars-d6.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,snapshot=on,file=$OUT/disk.img \
  -device ide-hd,drive=disk,bus=ide.2 \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/d6-serial.log -monitor none
code=$?
grep -a "HELIX-" "$OUT/d6-serial.log" | sed "s/\r//; s/^/  /"
echo "[d6] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/d6-serial.log"; then
  bad "Hélix's boot did not pass"
fi
grep -aq "HELIX-TASK ahci: ahci: .*ports with an ATA disk: 0 2; serving port 2 (helixfs on it)" "$OUT/d6-serial.log" ||
  bad "the driver did not say it serves port 2, the disk with helixfs, with a disk on port 0 too"
if [ -f "$OUT/linux.log" ]; then
  grep -a "^HELIX-DISK " "$OUT/linux.log" | tr -d "\r" > /tmp/d6-linux-lines
  grep -a "^HELIX-DISK " "$OUT/d6-serial.log" | tr -d "\r" > /tmp/d6-helix-lines
  if [ "$(wc -l < /tmp/d6-linux-lines)" = 10 ] && diff /tmp/d6-linux-lines /tmp/d6-helix-lines > /tmp/d6-diff; then
    echo "[d6] N5.3: the 10 HELIX-DISK lines, the same as Linux's"
  else
    bad "N5.3: the HELIX-DISK lines differ from Linux's:"
    sed "s/^/  /" /tmp/d6-diff
  fi
else
  bad "no /out/linux.log (kernel/linux-bench/boot.sh makes it): N5.3 not compared with Linux"
fi

# 2. The chain of mejora 7, on the AHCI controller.
DISK=ahci bash /k/m7.sh || bad "the chain of mejora 7 on AHCI did not pass"
[ "$fail" = 0 ]
