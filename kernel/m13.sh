#!/usr/bin/env bash
# Mejora 13 (docs/nucleo.md), a quick boot while it is built, never a pass: the kernel and its
# loader built here, then one normal boot in QEMU with -smp 4 and one with -smp 1, in the Hélix
# Live builder container as kernel/run.sh does. The disk, its seal and the boot partition are the
# ones an earlier kernel/run.sh left in kernel/out (disk.img, disk.seal, esp), so a boot takes
# minutes and not the half hour of making the disk again; the kernel is built with that disk's
# seal. Each boot is cut at M13_TIMEOUT seconds (1200 by default); the serial port goes to
# kernel/out/m13/serial-smpN.log. It fails if S1's check (M13.1) did not pass in each boot.
#   bash kernel/m13.sh                         -smp 4, then -smp 1
#   SMP=4 M13_TIMEOUT=300 bash kernel/m13.sh   only -smp 4, cut at 300 s
#   X2APIC=1 SMP=4 bash kernel/m13.sh          the same, the local APICs in x2APIC mode (a boot
#                                              file `x2apic`), as mejora 14's firmware may leave them
#   ONLY=M13 SMP=4 bash kernel/m13.sh          the disk, N8 four times, then S2 to S4 (a boot file
#                                              `only`)
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
SMP=${SMP:-4 1}
for f in out/disk.img out/disk.seal out/esp/HELIX/PROGRAMS; do
  [ -e "$f" ] || { echo "[m13] there is no kernel/$f: bash kernel/run.sh makes it"; exit 1; }
done

echo "[m13] build"
RUSTFLAGS="-C relocation-model=static" cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
HELIX_SEAL=$(cat out/disk.seal) HELIX_USER_DIR="$HERE/target/user/x86_64-unknown-none/release" \
  cargo build -q --release -p helix-kernel --target x86_64-unknown-none
HELIX_KERNEL_ELF="$HERE/target/x86_64-unknown-none/release/helix-kernel" \
  cargo build -q --release -p helix-boot --target x86_64-unknown-uefi
mkdir -p out/m13
# A copy, not the file cargo leaves as a hard link (AGENTS.md: Docker Desktop can serve it stale).
cp target/x86_64-unknown-uefi/release/helix-boot.efi out/m13/BOOTX64.EFI

MSYS_NO_PATHCONV=1 docker run --rm -e SMP="$SMP" -e M13_TIMEOUT="${M13_TIMEOUT:-1200}" -e X2APIC="${X2APIC:-0}" -e ONLY="${ONLY:-}" \
  -v "$HERE/out:/out" helix-os-builder bash -c '
  status=0
  for n in $SMP; do
    # The boot partition of the earlier run, with the new loader and without a file "only" (but
    # the one ONLY says).
    rm -rf /tmp/esp && cp -r /out/esp /tmp/esp && rm -f /tmp/esp/HELIX/PROGRAMS/only
    [ "$X2APIC" = 1 ] && echo on > /tmp/esp/HELIX/PROGRAMS/x2apic
    [ -n "$ONLY" ] && echo "$ONLY" > /tmp/esp/HELIX/PROGRAMS/only
    mkdir -p /tmp/esp/EFI/BOOT && cp /out/m13/BOOTX64.EFI /tmp/esp/EFI/BOOT/BOOTX64.EFI
    cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
    log=/out/m13/serial-smp$n.log
    # QEMU 8.2 under TCG has no x2APIC: it says so, and the kernel says the CPU has none.
    cpu=max
    [ "$X2APIC" = 1 ] && cpu=max,+x2apic
    timeout "$M13_TIMEOUT" qemu-system-x86_64 -machine q35 -cpu "$cpu" -m 1024 -smp "$n" -no-reboot \
      -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
      -drive if=pflash,format=raw,file=/tmp/vars.fd \
      -drive format=raw,file=fat:rw:/tmp/esp \
      -drive if=none,id=disk,format=raw,readonly=on,file=/out/disk.img \
      -device virtio-blk-pci,drive=disk,disable-legacy=on \
      -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
      -display none -vga std -serial file:$log -monitor none
    code=$?
    # The CPUs, and every check that did not pass (the whole log is in out/m13).
    grep -a "HELIX-BOOT: helix-boot: the ACPI\|HELIX-BOOT: helix-boot: the page\|HELIX-KERNEL: cpu\|HELIX-KERNEL: firmware\|HELIX-KERNEL: apic\|HELIX-KERNEL: mejora 13\|HELIX-KERNEL: M13\|HELIX-KERNEL: on cpu\|HELIX-KERNEL: ONLY\|: FAIL\|PANIC" $log | sed "s/\r//; s/^/  /"
    echo "[m13] -smp $n: QEMU exit $code; $(grep -ac "^HELIX-KERNEL: [A-Z][0-9]*\.[0-9]* .*: PASS" $log) checks passed, $(grep -ac "^HELIX-KERNEL: [A-Z][0-9]*\.[0-9]* .*: FAIL" $log) failed"
    grep -aq "HELIX-KERNEL: M13.1 the CPUs start: PASS" $log || status=1
  done
  exit $status'
