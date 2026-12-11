#!/usr/bin/env bash
# The fast loop: every crate of the kernel workspace built and linted for the target it runs on,
# natively (on a Mac too: no Docker, no QEMU), in well under a minute. Exit 0 = it builds, and
# clippy and rustfmt have nothing to say. It runs no test and boots nothing: kernel/run.sh does.
#   bash kernel/lint.sh            (LINT_FIX=1: let clippy apply what it can first)
set -euo pipefail
cd "$(dirname "$0")"
here="$(pwd -W 2> /dev/null || pwd)"
# (macOS's bash is 3.2: an empty array under set -u is "unbound", hence the string.)
fix=""
[ "${LINT_FIX:-0}" = 1 ] && fix="--fix --allow-dirty --allow-staged"
# shellcheck disable=SC2086
lint() { cargo clippy -q $fix --release "$@" -- -D warnings; }

cargo fmt --all --check
# The ring-3 programs first: the kernel carries them (helix-kernel/src/programs.rs).
RUSTFLAGS="-C relocation-model=static" lint -p helix-user --target x86_64-unknown-none --target-dir target/user
RUSTFLAGS="-C relocation-model=static" \
  cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
export HELIX_USER_DIR="$here/target/user/x86_64-unknown-none/release"
lint -p helix-kernel --target x86_64-unknown-none
cargo build -q --release -p helix-kernel --target x86_64-unknown-none
# The loader carries the kernel.
HELIX_KERNEL_ELF="$here/target/x86_64-unknown-none/release/helix-kernel" lint -p helix-boot --target x86_64-unknown-uefi
# The programs for Linux's ABI, as kernel/run.sh builds them.
lint -p linux-bench -p linux-check -p helix-launch -p helix-api -p helix-display -p helix-sound -p helix-term \
  -p helix-time -p helix-session -p helix-install -p helix-get -p helix-net --target x86_64-unknown-linux-musl
# linuxkpi as ring 3 runs it; and what has host code and host tests, with them.
RUSTFLAGS="-C relocation-model=static" \
  lint -p linuxkpi --features ring3 --target x86_64-unknown-none --target-dir target/user
# shellcheck disable=SC2086
cargo clippy -q $fix -p linuxkpi -p ndiskpi -p helix-net -p helix-install -p helix-get --all-targets -- -D warnings
# windows-check, a Windows program (N10).
lint -p windows-check --target x86_64-pc-windows-gnu
echo "kernel/lint.sh: it builds, and clippy and rustfmt have nothing to say"
