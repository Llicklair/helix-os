#!/usr/bin/env bash
# Mejora 5 (docs/fase1.md): the host's evaluations on the dev halves (ADFA-LD, PLAID,
# LID-DS), into OUT. With FEATURES=fixed, with the engine's integer arithmetic instead of
# f64: the same evaluations, to compare with the default build's.
#   bash lab/fixed-eval.sh OUT            FEATURES=fixed bash lab/fixed-eval.sh OUT
set -euo pipefail
# An evaluation that misses its gate exits with 1 (the dev halves do): its files still count.
cd "$(dirname "$0")/.."
OUT=$1
mkdir -p "$OUT"
# Its own target dir: `helix top` may be running from target/release.
if [ -n "${FEATURES:-}" ]; then
  cargo build -q --release -p helix --target-dir target/eval-fixed --features "helix-immune/$FEATURES"
  HELIX=target/eval-fixed/release/helix
else
  cargo build -q --release -p helix --target-dir target/eval
  HELIX=target/eval/release/helix
fi
"$HELIX" eval adfa lab/data/adfa/ADFA-LD --half dev --calibrate dev --json "$OUT/adfa-dev.json" > "$OUT/adfa-dev.md" || true
"$HELIX" eval plaid lab/data/plaid --half dev --window 50 --json "$OUT/plaid-dev.json" > "$OUT/plaid-dev.md" || true
"$HELIX" eval lidds lab/data/lidds --half dev --window 200 --json "$OUT/lidds-dev.json" > "$OUT/lidds-dev.md" || true
sha256sum "$OUT"/*.json "$OUT"/*.md
