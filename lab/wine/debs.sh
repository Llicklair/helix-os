#!/usr/bin/env bash
# Hito N10, inside helix-wine-ref: for each package=version of packages.txt (packages.sh's), the
# .deb's path in Ubuntu's archive and its SHA-256, one line each: "sha256 pool/path".
#   debs.sh packages.txt > debs.txt
set -u
apt-get update -qq > /dev/null 2>&1
mkdir -p /tmp/debs && cd /tmp/debs
grep -v '^link' "$1" | awk '{print $2}' | grep -v '^=' | sort -u | while read -r pv; do
  pkg=${pv%%=*}
  ver=${pv#*=}
  file=$(apt-cache show "$pkg=$ver" 2> /dev/null | awk '/^Filename:/ {print $2; exit}')
  if [ -z "$file" ]; then
    echo "MISSING $pv"
    continue
  fi
  apt-get download -qq "$pkg=$ver" > /dev/null 2>&1
  deb=$(ls -t ./*.deb | head -1)
  echo "$(sha256sum "$deb" | cut -d' ' -f1) ${file#pool/main/}"
  rm -f ./*.deb
done
