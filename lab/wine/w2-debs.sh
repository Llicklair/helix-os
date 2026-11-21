#!/usr/bin/env bash
# W2's research, after w2.sh: for each package=version of MISSING (w2.sh's missing.txt), its .deb's
# SHA-256 and its path in Ubuntu's archive, as kernel/wine-debs.txt has them ("SHA256 pool/...").
# Inside ubuntu:24.04, as root.
#   w2-debs.sh MISSING >> kernel/wine-debs.txt
set -u
apt-get update -qq > /dev/null 2>&1
mkdir -p /tmp/debs && cd /tmp/debs || exit 1
while read -r pv; do
  [ -n "$pv" ] || continue
  pkg=${pv%%=*}
  ver=${pv#*=}
  file=$(apt-cache show "$pkg=$ver" 2> /dev/null | awk '/^Filename:/ {print $2; exit}')
  if [ -z "$file" ]; then
    echo "MISSING $pv" >&2
    continue
  fi
  rm -f ./*.deb
  apt-get download -qq "$pkg=$ver" > /dev/null 2>&1
  deb=$(ls ./*.deb | head -1)
  echo "$(sha256sum "$deb" | cut -d' ' -f1) $file"
done < "$1"
