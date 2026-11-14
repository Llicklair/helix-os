#!/usr/bin/env bash
# Hito N13 (docs/nucleo.md): how kernel/n13-debs.txt was made. In a plain Ubuntu 24.04 container
# (Linux as a tool of the development machine), apt installs the desktop's programs, and the
# list is the packages that own a file the desktop's session opened when it was traced
# (docs/evidence/n13/sonda/st3-abiertos.txt), with the SHA-256 of each .deb and where it is in
# the archive, as apt's index says them. What their Depends add and the session never opens
# (systemd, D-Bus, bubblewrap, PAM...) is left out. The packages the disk has from earlier
# hitos (glibc, OpenSSL, coreutils, BusyBox) stay as they were fixed there. The files the
# session opened that no package owns (made when a package is installed) go to stderr.
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD:/src:ro" ubuntu:24.04 bash /src/kernel/n13-debs.sh > kernel/n13-debs.txt
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
ROOTS="libwebkit2gtk-4.1-0 libgl1-mesa-dri python3.12 fonts-dejavu-core shared-mime-info"
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends $ROOTS > /dev/null 2>&1
: > /tmp/owners
while read -r path; do
  owner=$(dpkg -S "$path" 2> /dev/null || dpkg -S "$(realpath -m "$path")" 2> /dev/null || dpkg -S "/usr$path" 2> /dev/null || true)
  if [ -n "$owner" ]; then
    # "pkg-a, pkg-b: /path" when two packages share a folder.
    echo "$owner" | head -1 | cut -d: -f1 | tr ',' '\n' | tr -d ' ' >> /tmp/owners
  else
    echo "not in a package: $path" >&2
  fi
done < /src/docs/evidence/n13/sonda/st3-abiertos.txt
# The interpreter itself: the probe ran /usr/bin/python3, a link of python3-minimal (not on the
# disk), to /usr/bin/python3.12, which the trace never names.
echo python3.12-minimal >> /tmp/owners
# The MIME database: gdk-pixbuf tells an image's format by GIO's MIME sniffing, and GTK loads the
# icons of its window's title bar so (helix-display has no server-side decorations); under cage
# in the probe, it never loaded an image.
echo shared-mime-info >> /tmp/owners
# GSettings' schemas: the session opens only the compiled file, which n13-build.sh makes from the
# schemas of the packages on the disk. glib-networking's GNOME proxy resolver asks for
# org.gnome.system.proxy, and without its schema GLib stops the network process (g_error, an
# int3): the first thing that stopped WebKit on Hélix (2026-11-14). The probe had the package.
echo gsettings-desktop-schemas >> /tmp/owners
echo "# Hito N13: the packages of Ubuntu 24.04 whose files the desktop's session opens, as"
echo "# kernel/n13-debs.sh found them ($(date -u +%F)): SHA-256 and where each is in the archive."
sort -u /tmp/owners | while read -r name; do
  case "$name" in libc6 | libssl3t64 | coreutils | busybox-static) continue ;; esac
  version=$(dpkg-query -W -f '${Version}' "$name")
  apt-cache show "$name=$version" | awk '/^SHA256: / { sha = $2 } /^Filename: / { file = $2 } /^$/ { exit } END { print sha, file }'
done
