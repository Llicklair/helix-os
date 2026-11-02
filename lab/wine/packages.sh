#!/usr/bin/env bash
# Hito N10's research, inside helix-wine-ref after n10.sh: which package each file of the
# smallest tree comes from (the prefix's are Wine's own, made by wineboot), with its SHA-256,
# and how much of the tree is the same content twice.
#   packages.sh TREE_LIST > packages.txt
set -u
while read -r rel; do
  p=${rel#.}
  case "$p" in
    /wine/*|/w/*|/proc/*|/dev/*|/tmp/*) continue ;;
  esac
  [ -L "$p" ] && { echo "link $p -> $(readlink "$p")"; continue; }
  [ -f "$p" ] || continue
  real=$(realpath "$p")
  pkg=$(dpkg -S "$real" 2> /dev/null | head -1 | cut -d: -f1)
  [ -z "$pkg" ] && pkg=$(dpkg -S "$p" 2> /dev/null | head -1 | cut -d: -f1)
  ver=$(dpkg-query -W -f '${Version}' "$pkg" 2> /dev/null)
  echo "$(sha256sum "$real" | cut -d' ' -f1) $pkg=$ver $real"
done < "$1"
