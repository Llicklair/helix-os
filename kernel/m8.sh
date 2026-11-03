#!/usr/bin/env bash
# Mejora 8 (docs/helixfs.md): snapshots. Runs inside the Hélix Live builder container, after
# mejora 7's chain (kernel/run.sh), with kernel/out at /out and the kernel folder at /k. It makes
# m8.img, a disk in helixfs version 3: the tree of N5, the BusyBox of N4 at /usr/bin/busybox
# (and /bin/sh, a link to it), linux-check, and 32 MiB free. Then it boots that one image
# three times in a row (S1 to S3), with the kernel without a seal (hito N11), never making it
# again. Each boot gets, as boot files, its number (m8.boot) and what the host says of the
# image just before it: the SHA-256 of the whole image (m8.sha256) and of each file
# (m8.manifest). In those boots the kernel tests only mejora 8 (tests_m8.rs). Last, it
# compares what the boots saw (LOOK): the state A of S1, after the rollback in S2, and at the
# start of S3; and what each kept with what the next found, and with what the host finds.
#   bash /k/m8.sh
set -uo pipefail
OUT=/out
PROGRAMS=$OUT/esp/HELIX/PROGRAMS
IMG=/tmp/m8.img
ESP=/tmp/esp-m8
fail=0
bad() {
  echo "[m8] $*"
  fail=1
}

python3 /k/helixfs.py "$IMG" --version 3 --free-mib 32 --file /usr/bin/busybox="$PROGRAMS/busybox" \
  --link /bin/sh=/usr/bin/busybox --file /usr/bin/linux-check="$PROGRAMS/linux-check" || exit 1
rm -rf "$ESP" && mkdir -p "$ESP/EFI/BOOT" "$ESP/HELIX/PROGRAMS" && cp "$OUT/unsealed/BOOTX64.EFI" "$ESP/EFI/BOOT/"
rm -f "$OUT"/m8-serial-*.log

# What the host says of the image, with its own code (helixfs.py --check) and sha256sum.
host() {
  rm -rf /tmp/m8tree && mkdir /tmp/m8tree
  if ! python3 /k/helixfs.py --check "$IMG" --tree /tmp/m8tree > /tmp/m8check; then
    bad "I3: $1, the host says the image is not good: $(cat /tmp/m8check)"
  fi
  sed "s/^/  [host] /" /tmp/m8check
  (cd /tmp/m8tree && find . -type f | LC_ALL=C sort | xargs -r sha256sum) > "$ESP/HELIX/PROGRAMS/m8.manifest"
  sha256sum "$IMG" | cut -d" " -f1 > "$ESP/HELIX/PROGRAMS/m8.sha256"
}
# The generation, the live table's SHA-256 and the free blocks the host found, as "G H F".
host_state() {
  sed -n "s/.*generation \([0-9]*\) .*, \([0-9]*\) free; .*table SHA-256 \([0-9a-f]*\): good.*/\1 \3 \2/p" /tmp/m8check
}
# What boot $1 says it found (at its start) or kept (at its end), as "G H F".
said() {
  grep -a "HELIX-KERNEL: M8: $2: " "$OUT/m8-serial-$1.log" | tr -d "\r" \
    | sed -n "s/.*generation \([0-9]*\), table SHA-256 \([0-9a-f]*\), .* free blocks \([0-9]*\).*/\1 \2 \3/p" | tail -1
}
# What LOOK said in boot $1 as $2, without the label.
looked() { grep -a "^HELIX-KEEP $2 " "$OUT/m8-serial-$1.log" | tr -d "\r" | sed "s/^HELIX-KEEP $2 //"; }
# Two LOOKs, the same byte for byte (and not empty): $1 and $2 as "boot when".
same() {
  looked $1 > /tmp/m8-a
  looked $2 > /tmp/m8-b
  if [ -s /tmp/m8-a ] && diff /tmp/m8-a /tmp/m8-b > /tmp/m8-diff; then
    echo "[m8] I2: $3: the same $(wc -l < /tmp/m8-a) lines of LOOK, byte for byte"
  else
    bad "I2: $3: not the same:"
    sed "s/^/  /" /tmp/m8-diff
  fi
}

pass=0
for boot in 1 2 3; do
  host "before S$boot"
  # I3 and I5: the host finds what the boot before kept (before S3, after the power cut, the
  # snapshot tres may or may not be there; the live tree and the free blocks are what S2 kept
  # if its superblock was never written).
  if [ "$boot" -gt 1 ]; then
    found=$(host_state)
    kept=$(said $((boot - 1)) kept)
    if [ "$boot" = 2 ] && [ "$found" != "$kept" ]; then
      bad "I3: before S2, the host finds $found, and S1 kept $kept"
    elif [ "$boot" = 3 ] && [ "${found% *}" != "${kept% *}" ] && [ "${found%% *}" != "$((${kept%% *} + 1))" ]; then
      bad "I5: before S3, the host finds $found, and S2 kept $kept"
    else
      echo "[m8] before S$boot, the host finds $found; S$((boot - 1)) kept $kept"
    fi
  fi
  echo "$boot" > "$ESP/HELIX/PROGRAMS/m8.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m8.fd
  timeout 900 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=/tmp/vars-m8.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,file=$IMG \
    -device virtio-blk-pci,drive=disk,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/m8-serial-$boot.log -monitor none
  code=$?
  grep -a "HELIX-" "$OUT/m8-serial-$boot.log" | grep -av "^HELIX-KEEP " | sed "s/\r//; s/^/  /"
  echo "[m8] S$boot: QEMU exit $code"
  if [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" "$OUT/m8-serial-$boot.log"; then
    pass=$((pass + 1))
  else
    bad "S$boot did not pass"
  fi
  if [ "$boot" = 2 ] && ! grep -aq "the power goes off now" "$OUT/m8-serial-2.log"; then
    bad "I5: S2 did not end with the power cut in the middle of SNAPSHOT tres"
  fi
done
# I2: the state A, after the rollback, and at the start of S3, byte for byte; and S2 started
# with what S1 left.
same "1 A" "2 rollback" "the rollback in S2 is the state A of S1"
same "1 A" "3 start" "S3 starts in the state A of S1"
same "1 end" "2 start" "S2 starts with what S1 left (the state B)"
host "after S3"
# I3 and I4 (b): after S3, the host finds what S3 kept, its free blocks too.
if [ "$(host_state)" = "$(said 3 kept)" ]; then
  echo "[m8] I4 b: after S3, the host finds what S3 kept, its free blocks too: $(host_state)"
else
  bad "I4 b: after S3, the host finds $(host_state), and S3 kept $(said 3 kept)"
fi
cp "$IMG" "$OUT/m8.img"
echo "[m8] $pass of 3 boots of the chain passed"
[ "$pass" = 3 ] && [ "$fail" = 0 ]
