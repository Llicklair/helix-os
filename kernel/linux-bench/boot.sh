#!/usr/bin/env bash
# Inside the Hélix Live builder container (kernel/run.sh): boots the Linux that Hélix Live
# uses (Ubuntu's 6.8, from the helix-os-work volume) in the same emulated machine as the
# Hélix kernel, with linux-bench as its init, and prints what a system call costs there
# (docs/nucleo.md, hito N2.6). With BusyBox and linux-check, they go in too, at /busybox
# and /linux-check, for the cases of hito N4. With the disk of hito N5 (its image and the same
# tree as a cpio archive), the tree goes in at /disk and the image is its virtio-blk disk.
# Mejora 7: with an ext4 image too, it is a second virtio-blk disk (/dev/vdb), written.
#   boot.sh <linux-bench binary> <out dir> [<busybox> <linux-check> [<disk image> <disk cpio> [<ext4 image>]]]
set -uo pipefail
BENCH=$1
OUT=$2
BUSYBOX=${3:-}
CHECK=${4:-}
DISK=${5:-}
DISK_CPIO=${6:-}
EXT4=${7:-}
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ]; then
  echo "[linux] no Linux kernel in the helix-os-work volume (bash os/os.sh, or kernel/linux-yardstick.sh, puts one there): not measured"
  exit 0
fi
# An initramfs with the program as /init and a console for it.
python3 - "$BENCH" /tmp/bench.cpio "$BUSYBOX" "$CHECK" << 'EOF'
import sys
out = bytearray()
ino = 0
def entry(name, mode, data=b"", rdev=(0, 0)):
    global ino, out
    ino += 1
    fields = [ino, mode, 0, 0, 2 if mode & 0o040000 else 1, 0, len(data), 0, 0, rdev[0], rdev[1], len(name) + 1, 0]
    out += ("070701" + "".join(f"{x:08x}" for x in fields)).encode() + name.encode() + b"\0"
    out += b"\0" * (-len(out) % 4)
    out += data + b"\0" * (-len(data) % 4)
entry("dev", 0o040755)
entry("dev/console", 0o020600, rdev=(5, 1))
entry("sys", 0o040755)
entry("init", 0o100755, open(sys.argv[1], "rb").read())
for name, path in (("busybox", sys.argv[3]), ("linux-check", sys.argv[4])):
    if path:
        entry(name, 0o100755, open(path, "rb").read())
entry("TRAILER!!!", 0)
open(sys.argv[2], "wb").write(out)
EOF
# Linux reads concatenated cpio archives one after another, each compressed or not: the disk's
# tree goes after, compressed (hito N10: with Wine it is 260 MB, in a machine of 1 GiB; W2, with
# what Wine's windows use, 440 MB, and 1 GiB could not unpack it: 2 GiB, since 2026-11-21).
DRIVE=()
if [ -n "$DISK" ]; then
  gzip -1 -c "$DISK_CPIO" >> /tmp/bench.cpio
  DRIVE=(-drive "if=none,id=disk,format=raw,readonly=on,file=$DISK" -device virtio-blk-pci,drive=disk,disable-legacy=on)
fi
if [ -n "$EXT4" ]; then
  DRIVE+=(-drive "if=none,id=keep,format=raw,file=$EXT4" -device virtio-blk-pci,drive=keep,disable-legacy=on)
fi
# Without SMAP (hito N10): QEMU's emulation takes the stack reads of an iretq in ring 3 for the
# kernel's, and with SMAP on, Linux kills the program (Wine returns from its system calls so).
# Linux 6.8 no longer takes nosmap on x86, so the emulated CPU goes without it. Hélix does not
# turn SMAP on.
timeout 3600 qemu-system-x86_64 -machine q35 -cpu max,-smap -m 2048 -no-reboot \
  -kernel "$KERNEL" -initrd /tmp/bench.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" \
  "${DRIVE[@]}" -display none -vga none -serial file:"$OUT/linux.log" -monitor none
grep -a "HELIX-LINUX" "$OUT/linux.log" | sed 's/\r//' || echo "[linux] the measurement did not come out: see $OUT/linux.log"
