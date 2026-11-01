#!/usr/bin/env bash
# Exports every LID-DS 2021 scenario under lab/data/lid-ds-2021/ (downloaded by hand from
# the Proton Drive link in github.com/LID-DS/LID-DS: each scenario a folder with
# training/, validation/ and test/ full of .zip recordings) into helix captures under
# lab/data/lidds/, for `helix eval lidds-select` and `helix eval lidds` (gate 1a'').
set -euo pipefail
cd "$(dirname "$0")"
SRC=data/lid-ds-2021
OUT=data/lidds
[ -d "$SRC" ] || { echo "no $SRC: download the scenarios first (docs/fase1.md, gate 1a'')"; exit 1; }
found=0
for scenario in "$SRC"/*/; do
  [ -d "$scenario/training" ] || continue
  name=$(basename "$scenario")
  echo "== $name"
  # -I: the recordings are downloaded data; nothing next to them is imported.
  python3 -I lidds_export.py "$scenario" "$OUT/$name"
  found=1
done
[ "$found" = 1 ] || { echo "no scenario with a training/ folder under $SRC"; exit 1; }
