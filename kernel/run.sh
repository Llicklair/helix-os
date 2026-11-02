#!/usr/bin/env bash
# Builds the Hélix kernel and its UEFI loader, and boots them RUNS times (3 by default) in
# QEMU with OVMF, in the Hélix Live builder container (docs/nucleo.md, hitos N1 and N2).
# Each boot has to end with "HELIX-KERNEL: PASS". Then it measures a system call on Linux
# in the same emulated machine (N2.6) and counts the lines of code (N1.6).
#   bash kernel/run.sh        RUNS=1 bash kernel/run.sh
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
RUNS=${RUNS:-3}

echo "[kernel] build"
# The user programs first (hito N2): for the lower half, so not with the kernel's code model.
RUSTFLAGS="-C relocation-model=static" cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
HELIX_USER_DIR="$HERE/target/user/x86_64-unknown-none/release" \
  cargo build -q --release -p helix-kernel --target x86_64-unknown-none
HELIX_KERNEL_ELF="$HERE/target/x86_64-unknown-none/release/helix-kernel" \
  cargo build -q --release -p helix-boot --target x86_64-unknown-uefi
# Linux's side of N2.6: a static program that is the whole of a Linux system's userspace.
cargo build -q --release -p linux-bench --target x86_64-unknown-linux-musl
mkdir -p out/esp/EFI/BOOT
cp target/x86_64-unknown-linux-musl/release/linux-bench out/linux-bench
cp target/x86_64-unknown-uefi/release/helix-boot.efi out/esp/EFI/BOOT/BOOTX64.EFI
echo "[kernel] kernel $(wc -c < target/x86_64-unknown-none/release/helix-kernel) bytes, loader with it inside $(wc -c < out/esp/EFI/BOOT/BOOTX64.EFI) bytes"

docker build -q -t helix-os-builder -f ../os/Dockerfile.builder ../os > /dev/null
status=0
MSYS_NO_PATHCONV=1 docker run --rm -e RUNS="$RUNS" -v "$HERE/out:/out" -v "$HERE:/k:ro" -v helix-os-work:/work:ro \
  helix-os-builder bash -c '
  pass=0
  for i in $(seq "$RUNS"); do
    cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
    # The boot test ends QEMU itself through isa-debug-exit: 33 is a pass, 35 a fail.
    timeout 600 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
      -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
      -drive if=pflash,format=raw,file=/tmp/vars.fd \
      -drive format=raw,file=fat:rw:/out/esp \
      -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
      -display none -vga std -serial file:/out/serial-$i.log -monitor none
    code=$?
    grep -a "HELIX-" /out/serial-$i.log | sed "s/\r//; s/^/  /"
    echo "[kernel] boot $i: QEMU exit $code"
    [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" /out/serial-$i.log && pass=$((pass + 1))
  done
  echo "[kernel] $pass of $RUNS boots passed"
  bash /k/linux-bench/boot.sh /out/linux-bench /out
  [ "$pass" = "$RUNS" ]' || status=$?

# N1.6: everything that runs in ring 0 is in this folder, and none of it comes from outside.
echo "[kernel] lines of Rust: kernel $(cat helix-kernel/src/*.rs | wc -l) (its boot tests $(cat helix-kernel/src/tests*.rs | wc -l)), boot info $(cat helix-bootinfo/src/*.rs | wc -l), loader $(cat helix-boot/src/*.rs | wc -l), user test programs $(cat helix-user/src/*.rs helix-user/src/bin/*.rs | wc -l)"
echo "[kernel] packages in the build: $(grep -c '^name = ' Cargo.lock) ($(grep '^name = ' Cargo.lock | cut -d'"' -f2 | tr '\n' ' '))"
exit $status
