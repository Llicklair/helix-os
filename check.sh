#!/usr/bin/env bash
# Every gate in one command; exit 0 = green. Run it before every commit.
set -euo pipefail
cd "$(dirname "$0")"

step() { printf '\n== %s\n' "$*"; }

step "format"
cargo fmt --all --check

step "lint"
cargo clippy --workspace --all-targets -q -- -D warnings

step "tests"
cargo test --workspace -q 2>&1 | grep -E "^test result|FAILED|panicked" || true
cargo test --workspace -q > /dev/null 2>&1

step "no_std: the engine, the law and the audit log build for bare metal (phase 3 target)"
cargo build -q -p helix-immune -p helix-policy -p helix-audit --target x86_64-unknown-none

step "the engine's integer arithmetic (the kernel's, mejora 5) passes the same tests"
cargo test -q -p helix-immune --features fixed --target-dir target/eval-fixed > /dev/null 2>&1
echo "  ok"

step "the Hélix kernel, its UEFI loader and its test programs build, with no package from outside the repository (docs/nucleo.md, N1.6)"
(
  cd kernel
  cargo fmt --all --check
  RUSTFLAGS="-C relocation-model=static" \
    cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
  HELIX_USER_DIR="$(pwd -W 2> /dev/null || pwd)/target/user/x86_64-unknown-none/release" \
    cargo build -q --release -p helix-kernel --target x86_64-unknown-none
  cargo build -q --release -p linux-bench -p linux-check -p helix-launch -p helix-api -p helix-display -p helix-sound -p helix-term -p helix-time -p helix-session -p helix-install -p helix-get --target x86_64-unknown-linux-musl
  HELIX_KERNEL_ELF="$(pwd -W 2> /dev/null || pwd)/target/x86_64-unknown-none/release/helix-kernel" \
    cargo build -q --release -p helix-boot --target x86_64-unknown-uefi
  # Hito N15: the network stack's own tests, on the host (two stacks on a cable in memory).
  cargo test -q -p helix-net 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p helix-net > /dev/null 2>&1
  # The fourth batch (docs/ampliacion.md): I1's installer (GPT, CRC32, FAT32, the data volume,
  # PBKDF2), on the host.
  cargo test -q -p helix-install 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p helix-install > /dev/null 2>&1
  # The fifth batch: A3's helix-get (Debian versions and dependencies, the archive's texts, ar,
  # tar, gzip, zstd and xz against the reference tools' vectors), on the host.
  cargo test -q -p helix-get 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p helix-get > /dev/null 2>&1
  # Hito N16: linuxkpi's loader of Linux's modules (a module made in the test; Ubuntu's
  # 8139too.ko too if LINUXKPI_KO names it), on the host, and its lints.
  cargo clippy -q -p linuxkpi --all-targets -- -D warnings
  # And linuxkpi the program, for ring 3, as kernel/run.sh builds it.
  RUSTFLAGS="-C relocation-model=static" \
    cargo clippy -q -p linuxkpi --features ring3 --target x86_64-unknown-none --target-dir target/user -- -D warnings
  cargo test -q -p linuxkpi 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p linuxkpi > /dev/null 2>&1
  # Hito N17: ndiskpi's loader of Windows's drivers (virtio-win's netkvm.sys too if NDISKPI_SYS
  # names it), on the host, and its lints.
  cargo clippy -q -p ndiskpi --all-targets -- -D warnings
  cargo test -q -p ndiskpi 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p ndiskpi > /dev/null 2>&1
  # W1: helix-sound's PulseAudio protocol against a client written as libpulse 16.1 reads and
  # writes it, its frames and its conversion of formats, on the host, and its lints.
  cargo clippy -q -p helix-sound --lib -- -D warnings
  cargo test -q -p helix-sound --lib 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p helix-sound --lib > /dev/null 2>&1
  # Hito N20: helix-sign (RSA, DER, PEM, EFI's db, the signed kernel) against openssl's signatures,
  # on the host, and its lints.
  cargo clippy -q -p helix-sign --all-targets -- -D warnings
  cargo test -q -p helix-sign 2>&1 | grep -E '^test result|FAILED|panicked' | grep -v ' 0 passed' | sed 's/^/  /'
  cargo test -q -p helix-sign > /dev/null 2>&1
)
# H1's codec logic and U2's merge of the accounts, which touch no hardware: plain rustc tests.
mkdir -p target/hda-tests target/accounts-tests
rustc --edition 2024 --test kernel/helix-user/src/bin/hda/tests.rs --out-dir target/hda-tests
target/hda-tests/tests -q 2>&1 | grep -E '^test result|FAILED|panicked' | sed 's/^/  /'
rustc --edition 2024 --test kernel/accounts-test.rs --out-dir target/accounts-tests
target/accounts-tests/accounts-test -q 2>&1 | grep -E '^test result|FAILED|panicked' | sed 's/^/  /'
target/hda-tests/tests -q > /dev/null 2>&1
target/accounts-tests/accounts-test -q > /dev/null 2>&1
# I2: inotify's logic.
mkdir -p target/inotify-tests
rustc --edition 2024 --test kernel/inotify-test.rs --out-dir target/inotify-tests
target/inotify-tests/inotify-test -q 2>&1 | grep -E '^test result|FAILED|panicked' | sed 's/^/  /'
target/inotify-tests/inotify-test -q > /dev/null 2>&1
if grep -q '^source = ' kernel/Cargo.lock; then
  echo "  kernel/Cargo.lock has packages from outside the repository:"
  grep -B2 '^source = ' kernel/Cargo.lock | grep '^name' | sed 's/^/    /'
  exit 1
fi
echo "  ok"

step "rule R3: only the control channel creates a HumanAuthorization (tests excepted), and in the kernel only the person's console (ampliacion.md, P1)"
bad=0
while IFS=: read -r file line _; do
  [ "$file" = "crates/helix/src/control.rs" ] && continue
  [ "$file" = "kernel/helix-kernel/src/person.rs" ] && continue
  tests_from=$(grep -n "^mod tests" "$file" | head -1 | cut -d: -f1 || true)
  if [ -z "$tests_from" ] || [ "$line" -lt "$tests_from" ]; then
    echo "  $file:$line creates a HumanAuthorization outside the control channel or the person's console"
    bad=1
  fi
done < <(grep -rn "HumanAuthorization::from_person" crates kernel --include=*.rs --exclude-dir=target --exclude-dir=out || true)
if [ "$bad" = 0 ]; then echo "  ok"; else exit 1; fi

step "mejora 14, P5: the internal disks' drivers have no command that writes (docs/nucleo.md)"
# Each driver's commands are in its `mod command`, and only those listed here are there.
commands() { awk '/^mod command \{/ { on = 1; next } on && /^\}/ { on = 0 } on && /pub const/ { sub(/^ +/, ""); print }' "$1"; }
nvme=kernel/helix-user/src/bin/nvme-read.rs
ahci=kernel/helix-user/src/bin/ahci-read.rs
bad=0
if [ "$(commands $nvme)" != "$(printf '%s\n' 'pub const IDENTIFY: u8 = 0x06;' 'pub const CREATE_IO_CQ: u8 = 0x05;' \
  'pub const CREATE_IO_SQ: u8 = 0x01;' 'pub const READ: u8 = 0x02;')" ]; then
  echo "  $nvme: its commands are not just IDENTIFY, CREATE I/O CQ, CREATE I/O SQ and READ"
  bad=1
fi
if [ "$(commands $ahci)" != "$(printf '%s\n' 'pub const IDENTIFY_DEVICE: u8 = 0xec;' 'pub const READ_DMA_EXT: u8 = 0x25;')" ]; then
  echo "  $ahci: its commands are not just IDENTIFY DEVICE and READ DMA EXT"
  bad=1
fi
# nvme: every command is one of those, and the I/O queue gets one, READ.
if grep 'words\[0\] =' $nvme | grep -qv 'command::' || [ "$(grep -c 'self\.io\.run(' $nvme)" != 1 ] ||
  ! grep -B40 'self\.io\.run(' $nvme | grep 'words\[0\] =' | tail -1 | grep -q 'command::READ as u32'; then
  echo "  $nvme: something other than its READ goes on the I/O queue"
  bad=1
fi
# ahci: every command issued is one of those, and the one command header never has the write bit.
if grep '\.run(dma, ' $ahci | grep -qv 'command::' || [ "$(grep -c 'write32(header,' $ahci)" != 1 ] ||
  ! grep -q '^ *write32(header, (pages as u32) << 16 | 5);$' $ahci; then
  echo "  $ahci: a command it issues is not its own, or its header could say write"
  bad=1
fi
if [ "$bad" = 0 ]; then echo "  ok"; else exit 1; fi

step "LF line endings (a CR breaks the lab scripts inside Linux)"
crlf=$(git ls-files --eol --cached --others --exclude-standard | grep -E "w/(crlf|mixed)" || true)
if [ -n "$crlf" ]; then echo "  CRLF in:"; echo "$crlf"; exit 1; fi
echo "  ok"

step "rule R9: zero telemetry (no network code, no unreviewed dependency)"
# Every crate helix is built from, reviewed: none opens a network connection. A new one
# fails here until someone reviews it and adds it (the lab's Python is test gear, not Hélix).
reviewed="block-buffer cfg-if cpufeatures crypto-common digest generic-array helix helix-audit helix-immune
helix-policy itoa libm memchr proc-macro2 quote serde serde_core serde_derive serde_json sha2 syn typenum
unicode-ident zmij"
bad=0
# The binary that ships is x86_64 Linux (musl): its tree, whatever the host. On an ARM host,
# cpufeatures pulls in libc for its own CPU detection, which no Hélix binary is built with.
for dep in $(cargo tree --workspace -e normal --prefix none --no-dedupe --target x86_64-unknown-linux-musl | sed 's/ (.*//; s/ v[0-9].*//' | sort -u); do
  case " $(echo $reviewed) " in
    *" $dep "*) ;;
    *) echo "  dependency not reviewed for R9: $dep"; bad=1 ;;
  esac
done
if grep -rnE '\b(std::net|TcpStream|UdpSocket|TcpListener|ToSocketAddrs)\b' crates --include=*.rs; then
  echo "  network code in the crates"; bad=1
fi
if grep -nE '\b(socket|connect|bind|sendto|getaddrinfo)[[:space:]]*\(' sensor/helix_sensor.c enforcer/helix_enforcer.c; then
  echo "  network calls in a BPF loader"; bad=1
fi
if [ "$bad" = 0 ]; then echo "  ok"; else exit 1; fi

step "lab policy parses"
cargo run -q -p helix -- policy check lab/policy.hx > /dev/null && echo "  ok"

step "all green"
