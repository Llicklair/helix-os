#!/usr/bin/env bash
# Builds the Hélix kernel and its UEFI loader, and boots them RUNS times (3 by default) in
# QEMU with OVMF, in the Hélix Live builder container (docs/nucleo.md, hitos N1 to N5).
# Each boot has to end with "HELIX-KERNEL: PASS". The Linux programs of hito N4 go on the
# boot partition, in \HELIX\PROGRAMS: BusyBox from Ubuntu's package (both SHA-256 checked)
# and linux-check. Then Linux runs in the same emulated machine: its measurements (N2.6,
# N3.6, N4.6) and the cases of N4, whose lines have to be the same, byte for byte, as in
# every boot of Hélix. Hito N5: the disk is made in helixfs by kernel/helixfs.py, and the
# host's SHA-256 of the image and of each file go on the boot partition (disk.sha256,
# disk.manifest); both machines get the image as their virtio-blk disk, and Linux the same
# tree in its initramfs. The N5 cases are compared as N4's. Last, the lines of code (N1.6).
#   bash kernel/run.sh        RUNS=1 bash kernel/run.sh
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
RUNS=${RUNS:-3}
# Hito N4.1: Ubuntu 24.04's busybox-static, as the package and its binary were fixed.
BUSYBOX_DEB=busybox-static_1.36.1-6ubuntu3.1_amd64.deb
BUSYBOX_DEB_SHA256=944b2728f53ceb3916cec2c962873c9951e612408099601751db2a0a5d81e0ed
BUSYBOX_SHA256=dbac288c29ba568459550a2da9e7ae0ded6b1fc728ee9fad3044c44e62d6ac14

echo "[kernel] build"
# The user programs first (hito N2): for the lower half, so not with the kernel's code model.
RUSTFLAGS="-C relocation-model=static" cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
HELIX_USER_DIR="$HERE/target/user/x86_64-unknown-none/release" \
  cargo build -q --release -p helix-kernel --target x86_64-unknown-none
HELIX_KERNEL_ELF="$HERE/target/x86_64-unknown-none/release/helix-kernel" \
  cargo build -q --release -p helix-boot --target x86_64-unknown-uefi
# Linux's side of N2.6: a static program that is the whole of a Linux system's userspace.
# And linux-check, the Linux program of N4.2, the same file on both.
cargo build -q --release -p linux-bench -p linux-check --target x86_64-unknown-linux-musl
mkdir -p out/esp/EFI/BOOT out/esp/HELIX/PROGRAMS out/busybox
cp target/x86_64-unknown-linux-musl/release/linux-bench out/linux-bench
cp target/x86_64-unknown-linux-musl/release/linux-check out/esp/HELIX/PROGRAMS/linux-check
if [ ! -f "out/busybox/$BUSYBOX_DEB" ]; then
  curl -fsSL -o "out/busybox/$BUSYBOX_DEB" "http://archive.ubuntu.com/ubuntu/pool/main/b/busybox/$BUSYBOX_DEB"
fi
echo "$BUSYBOX_DEB_SHA256  out/busybox/$BUSYBOX_DEB" | sha256sum -c --quiet -
cp target/x86_64-unknown-uefi/release/helix-boot.efi out/esp/EFI/BOOT/BOOTX64.EFI
echo "[kernel] kernel $(wc -c < target/x86_64-unknown-none/release/helix-kernel) bytes, loader with it inside $(wc -c < out/esp/EFI/BOOT/BOOTX64.EFI) bytes"

docker build -q -t helix-os-builder -f ../os/Dockerfile.builder ../os > /dev/null
status=0
MSYS_NO_PATHCONV=1 docker run --rm -e RUNS="$RUNS" -e BUSYBOX_DEB="$BUSYBOX_DEB" -e BUSYBOX_SHA256="$BUSYBOX_SHA256" \
  -v "$HERE/out:/out" -v "$HERE:/k:ro" -v helix-os-work:/work:ro helix-os-builder bash -c '
  set -o pipefail
  dpkg-deb --fsys-tarfile "/out/busybox/$BUSYBOX_DEB" | tar -xO ./usr/bin/busybox > /out/esp/HELIX/PROGRAMS/busybox
  echo "$BUSYBOX_SHA256  /out/esp/HELIX/PROGRAMS/busybox" | sha256sum -c --quiet - || exit 1
  # Hito N5: the disk, and what the host says of it, with its own tools.
  rm -rf /tmp/tree && python3 /k/helixfs.py /out/disk.img --cpio /out/disk.cpio --tree /tmp/tree || exit 1
  sha256sum /out/disk.img | cut -d" " -f1 > /out/esp/HELIX/PROGRAMS/disk.sha256
  (cd /tmp/tree && find . -type f | LC_ALL=C sort | xargs sha256sum) > /out/esp/HELIX/PROGRAMS/disk.manifest
  sed "s/^/  [host] /" /out/esp/HELIX/PROGRAMS/disk.manifest
  pass=0
  for i in $(seq "$RUNS"); do
    cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
    # The boot test ends QEMU itself through isa-debug-exit: 33 is a pass, 35 a fail.
    timeout 600 qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
      -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
      -drive if=pflash,format=raw,file=/tmp/vars.fd \
      -drive format=raw,file=fat:rw:/out/esp \
      -drive if=none,id=disk,format=raw,readonly=on,file=/out/disk.img \
      -device virtio-blk-pci,drive=disk,disable-legacy=on \
      -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
      -display none -vga std -serial file:/out/serial-$i.log -monitor none
    code=$?
    grep -a "HELIX-" /out/serial-$i.log | sed "s/\r//; s/^/  /"
    echo "[kernel] boot $i: QEMU exit $code"
    [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" /out/serial-$i.log && pass=$((pass + 1))
  done
  echo "[kernel] $pass of $RUNS boots passed"
  bash /k/linux-bench/boot.sh /out/linux-bench /out /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check \
    /out/disk.img /out/disk.cpio
  # N4.1 and N4.2: every case, the same line on Linux and in every boot of Hélix.
  grep -a "^HELIX-CASE" /out/linux.log | tr -d "\r" > /tmp/linux-cases
  same=0
  for i in $(seq "$RUNS"); do
    grep -a "^HELIX-CASE" /out/serial-$i.log | tr -d "\r" > /tmp/helix-cases
    if [ "$(wc -l < /tmp/linux-cases)" = 17 ] && diff /tmp/linux-cases /tmp/helix-cases > /tmp/diff; then
      same=$((same + 1))
    else
      echo "[kernel] boot $i: the cases differ from Linux:"
      sed "s/^/  /" /tmp/diff
    fi
  done
  echo "[kernel] N4.1/N4.2: the 17 cases identical to Linux in $same of $RUNS boots ($(wc -l < /tmp/linux-cases) lines from Linux)"
  # N5.3: the disk cases, the same way.
  grep -a "^HELIX-DISK" /out/linux.log | tr -d "\r" > /tmp/linux-disk
  same_disk=0
  for i in $(seq "$RUNS"); do
    grep -a "^HELIX-DISK" /out/serial-$i.log | tr -d "\r" > /tmp/helix-disk
    if [ "$(wc -l < /tmp/linux-disk)" = 10 ] && diff /tmp/linux-disk /tmp/helix-disk > /tmp/diff; then
      same_disk=$((same_disk + 1))
    else
      echo "[kernel] boot $i: the disk cases differ from Linux:"
      sed "s/^/  /" /tmp/diff
    fi
  done
  echo "[kernel] N5.3: the 10 disk cases identical to Linux in $same_disk of $RUNS boots ($(wc -l < /tmp/linux-disk) lines from Linux)"
  [ "$pass" = "$RUNS" ] && [ "$same" = "$RUNS" ] && [ "$same_disk" = "$RUNS" ]' || status=$?

# N1.6: everything that runs in ring 0 is in this folder, and none of it comes from outside.
echo "[kernel] lines of Rust: kernel $(cat helix-kernel/src/*.rs | wc -l) (its boot tests $(cat helix-kernel/src/tests*.rs | wc -l)), boot info $(cat helix-bootinfo/src/*.rs | wc -l), loader $(cat helix-boot/src/*.rs | wc -l), user programs $(cat helix-user/src/*.rs helix-user/src/bin/*.rs | wc -l) (the disk's driver $(wc -l < helix-user/src/bin/virtio-blk.rs), its file server $(wc -l < helix-user/src/bin/fs.rs)), shared protocols $(cat fs-protocol.rs block-protocol.rs | wc -l)"
echo "[kernel] packages in the build: $(grep -c '^name = ' Cargo.lock) ($(grep '^name = ' Cargo.lock | cut -d'"' -f2 | tr '\n' ' '))"
exit $status
