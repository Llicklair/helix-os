#!/usr/bin/env bash
# Mejora 7 (docs/helixfs.md): what is written is kept on the disk. Runs inside the Hélix Live
# builder container, after the normal boots of kernel/run.sh, with kernel/out at /out and the
# kernel folder at /k. It makes m7.img, a disk in helixfs version 2 that the file server writes:
# the tree of N5, the BusyBox of N4 at /usr/bin/busybox (and /bin/sh, a link to it),
# linux-check, and 32 MiB free. Then it boots that one image three times in a row (P1 to P3),
# never making it again. Each boot gets, as boot files, its number (m7.boot) and what the host
# says of the image just before it: the SHA-256 of the whole image (m7.sha256) and of each
# file (m7.manifest, from helixfs.py --check --tree and sha256sum). In those boots the kernel
# tests only mejora 7 (tests_m7.rs). Last, it compares each boot with the one before, and with
# what the host finds in the image.
#   bash /k/m7.sh
#   DISK=ahci bash /k/m7.sh           the same, the disk on port 2 of the AHCI controller (ampliacion.md,
#                                     D6); DISK=nvme, an NVMe controller (D1)
set -uo pipefail
OUT=/out
PROGRAMS=$OUT/esp/HELIX/PROGRAMS
# The image lives in the container, not in the folder shared with Windows: its writes and
# flushes go to a disk of Linux, as those of the ext4 image Linux is measured on.
IMG=/tmp/m7.img
ESP=/tmp/esp-m7
fail=0
bad() {
  echo "[m7] $*"
  fail=1
}
DEVICE=(-device virtio-blk-pci,drive=disk,disable-legacy=on)
[ "${DISK:-virtio}" = ahci ] && DEVICE=(-device ide-hd,drive=disk,bus=ide.2)
[ "${DISK:-virtio}" = nvme ] && DEVICE=(-device nvme,serial=helix0,drive=disk)

python3 /k/helixfs.py "$IMG" --version 2 --free-mib 32 --file /usr/bin/busybox="$PROGRAMS/busybox" \
  --link /bin/sh=/usr/bin/busybox --file /usr/bin/linux-check="$PROGRAMS/linux-check" || exit 1
# A kernel without a seal (hito N11): this disk changes in every boot.
rm -rf "$ESP" && mkdir -p "$ESP/EFI/BOOT" "$ESP/HELIX/PROGRAMS" && cp "$OUT/unsealed/BOOTX64.EFI" "$ESP/EFI/BOOT/"
rm -f "$OUT"/m7-serial-*.log

# What the host says of the image, with code of its own (helixfs.py --check, Python and
# hashlib) and with sha256sum: the boot files of the next boot.
host() {
  rm -rf /tmp/m7tree && mkdir /tmp/m7tree
  if ! python3 /k/helixfs.py --check "$IMG" --tree /tmp/m7tree > /tmp/m7check; then
    bad "C2 c: $1, the host says the image is not good: $(cat /tmp/m7check)"
  fi
  sed "s/^/  [host] /" /tmp/m7check
  (cd /tmp/m7tree && find . -type f | LC_ALL=C sort | xargs -r sha256sum) > "$ESP/HELIX/PROGRAMS/m7.manifest"
  sha256sum "$IMG" | cut -d" " -f1 > "$ESP/HELIX/PROGRAMS/m7.sha256"
  echo "  [host] $1: the image SHA-256 $(cat "$ESP/HELIX/PROGRAMS/m7.sha256"), $(wc -l < "$ESP/HELIX/PROGRAMS/m7.manifest") files"
}
# The generation and table SHA-256 the host found, as "G H".
host_state() { sed -n "s/.*generation \([0-9]*\) .*table SHA-256 \([0-9a-f]*\): good.*/\1 \2/p" /tmp/m7check; }
# What boot $1 says it found (at its start) or kept (at its end), as "G H".
said() {
  grep -a "HELIX-KERNEL: M7: $2: " "$OUT/m7-serial-$1.log" | tr -d "\r" \
    | sed -n "s/.*generation \([0-9]*\), table SHA-256 \([0-9a-f]*\).*/\1 \2/p" | tail -1
}
# What LOOK said in boot $1 at its $2 (start or end), without the label.
looked() { grep -a "^HELIX-KEEP $2 " "$OUT/m7-serial-$1.log" | tr -d "\r" | sed "s/^HELIX-KEEP $2 //"; }

pass=0
for boot in 1 2 3; do
  host "before P$boot"
  # C2 c and C3 b: the host finds what the boot before kept (before P3, after the power cut).
  if [ "$boot" -gt 1 ]; then
    if [ "$(host_state)" = "$(said $((boot - 1)) kept)" ]; then
      echo "[m7] C2 c: before P$boot, the host finds what P$((boot - 1)) kept: $(host_state)"
    else
      bad "C2 c: before P$boot, the host finds $(host_state), and P$((boot - 1)) kept $(said $((boot - 1)) kept)"
    fi
  fi
  echo "$boot" > "$ESP/HELIX/PROGRAMS/m7.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-m7.fd
  # The disk is written: no readonly here.
  timeout 900 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=/tmp/vars-m7.fd \
    -drive format=raw,file=fat:rw:$ESP \
    -drive if=none,id=disk,format=raw,file=$IMG \
    "${DEVICE[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$OUT/m7-serial-$boot.log -monitor none
  code=$?
  grep -a "HELIX-" "$OUT/m7-serial-$boot.log" | grep -av "^HELIX-KEEP " | sed "s/\r//; s/^/  /"
  echo "[m7] P$boot: QEMU exit $code"
  if [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" "$OUT/m7-serial-$boot.log"; then
    pass=$((pass + 1))
  else
    bad "P$boot did not pass"
  fi
  if [ "$boot" = 2 ] && ! grep -aq "the power goes off now" "$OUT/m7-serial-2.log"; then
    bad "C3 b: P2 did not end with the power cut in the middle of a commit"
  fi
  if [ "$boot" -gt 1 ]; then
    before=$((boot - 1))
    # C1: what this boot sees at its start is what the one before saw at its end.
    looked "$before" end > /tmp/m7-end
    looked "$boot" start > /tmp/m7-start
    if [ -s /tmp/m7-end ] && diff /tmp/m7-end /tmp/m7-start > /tmp/m7-diff; then
      echo "[m7] C1: P$boot sees at its start what P$before saw at its end, byte for byte ($(wc -l < /tmp/m7-end) lines of LOOK)"
    else
      bad "C1: P$boot does not see at its start what P$before saw at its end:"
      sed "s/^/  /" /tmp/m7-diff
    fi
    # C1 and C3 b: it found what the one before kept (for P3, after the power cut in P2), and so did the host.
    if [ -n "$(said "$before" kept)" ] && [ "$(said "$boot" found)" = "$(said "$before" kept)" ]; then
      echo "[m7] C1/C3: P$boot found what P$before kept: generation and table SHA-256 $(said "$before" kept)"
    else
      bad "C1/C3: P$boot found $(said "$boot" found), and P$before kept $(said "$before" kept)"
    fi
  fi
done
host "after P3"
if [ "$(host_state)" = "$(said 3 kept)" ]; then
  echo "[m7] C2 c: after P3, the host finds what P3 kept: $(host_state)"
else
  bad "C2 c: after P3, the host finds $(host_state), and P3 kept $(said 3 kept)"
fi
cp "$IMG" "$OUT/m7.img"
echo "[m7] $pass of 3 boots of the chain passed"
[ "$pass" = 3 ] && [ "$fail" = 0 ]
