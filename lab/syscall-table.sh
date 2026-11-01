#!/usr/bin/env bash
# Regenerates crates/helix-immune/src/syscall_table.rs from the kernel headers
# (linux-libc-dev on Ubuntu 24.04) inside the lab base image.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p lab/data
MSYS_NO_PATHCONV=1 docker run --rm helix-lab-base bash -c '
  apt-get update -qq >/dev/null && apt-get install -y -qq linux-libc-dev >/dev/null 2>&1
  for abi in 64 32; do
    echo "== $abi"
    grep -E "^#define __NR_[a-z0-9_]+ [0-9]+$" /usr/include/x86_64-linux-gnu/asm/unistd_$abi.h \
      | awk "{sub(\"__NR_\",\"\",\$2); print \$3, \$2}"
  done' > lab/data/syscalls.txt
awk '
/^== 64/ {abi="X86_64"; next} /^== 32/ {abi="I386"; next}
NF==2 { t[abi]=t[abi] sprintf("    (%d, \"%s\"),\n", $1, $2) }
END {
  print "//! System call names, so explanations say `execve` instead of \"syscall 59\"."
  print "//! Generated from `asm/unistd_64.h` and `asm/unistd_32.h` (linux-libc-dev,"
  print "//! Ubuntu 24.04) by `lab/syscall-table.sh`. Do not edit by hand."
  print ""
  print "/// x86_64: the numbering of the live eBPF sensor."
  print "pub(crate) static X86_64: &[(u16, &str)] = &["; printf "%s", t["X86_64"]; print "];"
  print ""
  print "/// i386: the numbering of ADFA-LD (32-bit Ubuntu 11.04)."
  print "pub(crate) static I386: &[(u16, &str)] = &["; printf "%s", t["I386"]; print "];"
}' lab/data/syscalls.txt > crates/helix-immune/src/syscall_table.rs
echo "table regenerated: $(grep -c '(' crates/helix-immune/src/syscall_table.rs) entries"
