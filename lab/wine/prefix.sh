#!/usr/bin/env bash
# Hito N10, inside helix-wine-ref as root, with /o mounted: Wine's prefix (its drive C:) for
# Hélix's disk, made by Wine's own wineboot as user 1000 (helix, at home in /wine), at
# /wine/pfx, as kernel/run.sh's cases use it; then /o/prefix.tar.
# W2 (docs/ampliacion.md): and, from that same prefix, the template of the people's prefixes,
# /usr/lib/helix/wine-prefix (kernel/helix-wine.sh makes each person's ~/.wine from it): a copy,
# with Wine's Wayland driver chosen by Wine's own reg (HKCU\Software\Wine\Drivers, Graphics), and
# .helix-template, its version and its user. N10's prefix does not change.
set -eu
usermod -l helix -d /wine ubuntu
mkdir -p /wine && chown 1000:1000 /wine
as1000() { runuser -u helix -- env -i HOME=/wine WINEPREFIX=/wine/pfx WINEDEBUG=-all PATH=/usr/bin:/bin "$@"; }
as1000 /usr/lib/wine/wine64 wineboot --init > /dev/null 2>&1
as1000 /usr/lib/wine/wineserver -w
echo disable > /wine/pfx/.update-timestamp
T=/usr/lib/helix/wine-prefix
mkdir -p "$(dirname "$T")"
# Hard links: the same files, kept once in the tar; but the registry, which Wine writes in place,
# copied.
cp -al /wine/pfx "$T"
for reg in system.reg user.reg userdef.reg; do
  rm "$T/$reg" && cp -p "/wine/pfx/$reg" "$T/$reg"
done
as1000 env WINEPREFIX="$T" /usr/lib/wine/wine64 reg add 'HKCU\Software\Wine\Drivers' /v Graphics /d wayland /f > /dev/null 2>&1
as1000 env WINEPREFIX="$T" /usr/lib/wine/wineserver -w
grep -q '"Graphics"="wayland"' "$T/user.reg"
rm -f "$T/wineserver" /wine/pfx/wineserver
echo "w2-1 helix" > "$T/.helix-template"
tar -C / -cf /o/prefix.tar wine/pfx usr/lib/helix/wine-prefix
