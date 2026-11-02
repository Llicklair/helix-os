#!/usr/bin/env bash
# Hito N10, inside helix-wine-ref as root, with /o mounted: Wine's prefix (its drive C:) for
# Hélix's disk, made by Wine's own wineboot as user 1000 (helix, at home in /wine), at
# /wine/pfx, as kernel/run.sh's cases use it; then /o/prefix.tar.
set -eu
usermod -l helix -d /wine ubuntu
mkdir -p /wine && chown 1000:1000 /wine
as1000() { runuser -u helix -- env -i HOME=/wine WINEPREFIX=/wine/pfx WINEDEBUG=-all PATH=/usr/bin:/bin "$@"; }
as1000 /usr/lib/wine/wine64 wineboot --init > /dev/null 2>&1
as1000 /usr/lib/wine/wineserver -w
echo disable > /wine/pfx/.update-timestamp
tar -C / -cf /o/prefix.tar wine/pfx
