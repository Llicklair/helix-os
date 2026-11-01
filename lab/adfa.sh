#!/usr/bin/env bash
# Downloads ADFA-LD (Creech and Hu, UNSW 2013) into lab/data/adfa/ADFA-LD.
# Source: a public mirror of the original zip (github.com/verazuo/...).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p data
if [ ! -d data/adfa-src ]; then
  git clone --depth 1 -q https://github.com/verazuo/a-labelled-version-of-the-ADFA-LD-dataset data/adfa-src
fi
mkdir -p data/adfa
unzip -q -o data/adfa-src/ADFA-LD.zip -d data/adfa
for d in Training_Data_Master Validation_Data_Master Attack_Data_Master; do
  echo "$d: $(find "data/adfa/ADFA-LD/$d" -type f | wc -l) traces"
done
