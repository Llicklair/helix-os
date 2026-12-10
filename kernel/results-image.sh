#!/usr/bin/env bash
# The stick's third partition (mejora 14, P2; kernel/stick.py): a FAT image of SIZE MiB with one
# file, RESULTS.LOG, which `xhci` writes the kernel's log into (xhci/stick.rs). Windows mounts
# it, so kernel/real.sh reads the file there. Its first block says "HELIX-RESULTS 1 CAPACITY";
# CAPACITY bytes of zeros follow. A new FAT gives a file its clusters one after another, so the
# file is one run of blocks on the partition (kernel/m14.sh checks it). Runs in the builder.
#   bash results-image.sh OUT.img [SIZE_MIB]
set -euo pipefail
out=$1
mib=${2:-16}
capacity=$(((mib - 4) * 1024 * 1024))
rm -f "$out"
mkfs.vfat -C -n HELIXRES "$out" $((mib * 1024)) > /dev/null
tmp=$(mktemp -d)
printf 'HELIX-RESULTS 1 %d\n' "$capacity" > "$tmp/RESULTS.LOG"
truncate -s $((512 + capacity)) "$tmp/RESULTS.LOG"
MTOOLS_SKIP_CHECK=1 mcopy -i "$out" "$tmp/RESULTS.LOG" ::RESULTS.LOG
rm -rf "$tmp"
