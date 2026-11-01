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

step "rule R3: only the control channel creates a HumanAuthorization (tests excepted)"
bad=0
while IFS=: read -r file line _; do
  [ "$file" = "crates/helix/src/control.rs" ] && continue
  tests_from=$(grep -n "^mod tests" "$file" | head -1 | cut -d: -f1 || true)
  if [ -z "$tests_from" ] || [ "$line" -lt "$tests_from" ]; then
    echo "  $file:$line creates a HumanAuthorization outside the control channel"
    bad=1
  fi
done < <(grep -rn "HumanAuthorization::from_person" crates --include=*.rs || true)
if [ "$bad" = 0 ]; then echo "  ok"; else exit 1; fi

step "LF line endings (a CR breaks the lab scripts inside Linux)"
crlf=$(git ls-files --eol --cached --others --exclude-standard | grep -E "w/(crlf|mixed)" || true)
if [ -n "$crlf" ]; then echo "  CRLF in:"; echo "$crlf"; exit 1; fi
echo "  ok"

step "lab policy parses"
cargo run -q -p helix -- policy check lab/policy.hx > /dev/null && echo "  ok"

step "all green"
