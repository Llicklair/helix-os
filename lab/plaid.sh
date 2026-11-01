#!/usr/bin/env bash
# Downloads PLAID, as encoded by DongTing (Zenodo 10.5281/zenodo.6627050, CC-BY-4.0),
# and exports it to lab/data/plaid/ as plain text (see lab/npz_export.py).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p data/dongting
if [ ! -f data/dongting/npz.zip ]; then
  curl -sSL -m 300 -o data/dongting/npz.zip "https://zenodo.org/api/records/6627050/files/npz.zip/content"
fi
uv run --quiet --no-project --python 3.11 --with "numpy<2" \
  python -I npz_export.py data/dongting/npz.zip npz/Plaid.npz data/plaid
