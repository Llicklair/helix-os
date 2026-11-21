#!/usr/bin/env bash
# ampliacion.md, X1: how kernel/apps/x1.txt was made. In a plain Ubuntu 24.04 container (Linux as
# a tool of the development machine), apt installs X1's programs (Xwayland, xterm, x11-apps,
# x11-utils), and the list is the packages that own a file they opened when kernel/x1-probe.sh ran
# them (docs/evidence/x1/abiertos.txt), with the SHA-256 of each .deb and where it is in the
# archive, as apt's index says them. Those the desktop's tree has already (kernel/n13-debs.txt)
# and those the disk has from earlier hitos (glibc, OpenSSL, coreutils, BusyBox) are left out.
# xkbcomp opens the keyboard's files from /usr/share/X11/xkb by relative paths (./keycodes/evdev).
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD:/src:ro" ubuntu:24.04 bash /src/kernel/x1-debs.sh > kernel/apps/x1.txt
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends xwayland xterm x11-apps x11-utils > /dev/null 2>&1
have=$(grep -v '^#' /src/kernel/n13-debs.txt | awk '{ n = $2; sub(".*/", "", n); sub("_.*", "", n); print n }')
: > /tmp/owners
while read -r path; do
  case "$path" in
    ./*) path=/usr/share/X11/xkb/${path#./} ;;
    /d/*) continue ;; # helix-display, ours
    /bin/sh) continue ;; # the disk's is BusyBox
  esac
  # The first of the path, where it leads and /usr's that a package owns (not its diversions:
  # libtirpc3t64 diverts its own library for the merged /usr).
  owner=
  for p in "$path" "$(realpath -m "$path")" "/usr$path"; do
    owner=$(dpkg -S "$p" 2> /dev/null | grep -v '^diversion' || true)
    [ -n "$owner" ] && break
  done
  if [ -n "$owner" ]; then
    echo "$owner" | head -1 | cut -d: -f1 | tr ',' '\n' | tr -d ' ' >> /tmp/owners
  else
    echo "not in a package: $path" >&2
  fi
done < /src/docs/evidence/x1/abiertos.txt
echo "# ampliacion.md, X1: the packages of Ubuntu 24.04 whose files Xwayland, xterm, xeyes, xev and xwininfo"
echo "# open (kernel/x1-probe.sh), and the desktop's tree has not, as kernel/x1-debs.sh found them ($(date -u +%F))."
sort -u /tmp/owners | while read -r name; do
  case "$name" in libc6 | libssl3t64 | coreutils | busybox-static) continue ;; esac
  if echo "$have" | grep -qx "$name"; then
    continue
  fi
  version=$(dpkg-query -W -f '${Version}' "$name")
  apt-cache show "$name=$version" | awk '/^SHA256: / { sha = $2 } /^Filename: / { file = $2 } /^$/ { exit } END { print sha, file }'
done
