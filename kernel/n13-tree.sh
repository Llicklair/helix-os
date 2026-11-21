#!/usr/bin/env bash
# Hito N13 (docs/nucleo.md), inside the Hélix Live builder container (kernel/run.sh): the
# desktop's tree, at DEST. Every file of the packages of kernel/n13-debs.txt, each package's
# SHA-256 checked, and of glibc's and OpenSSL's as kernel/run.sh fixed them (LIBC_DEB,
# LIBSSL_DEB: the disk had only the loader, libc.so.6 and libcrypto.so.3 of them); what the
# packages make when they are installed (out/n13/generated.tar, from kernel/n13-build.sh); and
# Hélix's own: the kiosk, the shell (ui/ and its server, which kernel/run.sh copies to
# out/n13/ui), the steps of the test, and the names of this machine (/etc/hosts,
# /etc/nsswitch.conf).
#   n13-tree.sh OUT DEST
set -euo pipefail
OUT=$1
DEST=$2
K=$(cd "$(dirname "$0")" && pwd)
rm -rf "$DEST" && mkdir -p "$DEST"
# And the fifth batch's programs (docs/ampliacion.md), each piece's list in kernel/apps/.
{ cat "$K/n13-debs.txt"; cat "$K"/apps/*.txt 2> /dev/null || true; } | grep -v '^#' | grep . | while read -r sha pool; do
  file=$OUT/packages/$(basename "$pool")
  echo "$sha  $file" | sha256sum -c --quiet -
  dpkg-deb -x "$file" "$DEST"
done
dpkg-deb -x "$OUT/packages/$LIBC_DEB" "$DEST"
dpkg-deb -x "$OUT/packages/$LIBSSL_DEB" "$DEST"
# ampliacion.md, A3: the packages this tree has whole, for helix-get's dependencies, in the format of
# /var/lib/dpkg/status.
mkdir -p "$DEST/var/lib/helix-get"
{ cat "$K/n13-debs.txt"; cat "$K"/apps/*.txt 2> /dev/null || true; } | grep -v '^#' | grep . | while read -r sha pool; do
  echo "$OUT/packages/$(basename "$pool")"
done | { cat; echo "$OUT/packages/$LIBC_DEB"; echo "$OUT/packages/$LIBSSL_DEB"; } | while read -r deb; do
  dpkg-deb -f "$deb" Package Version Architecture Multi-Arch Provides && echo
done > "$DEST/var/lib/helix-get/system"
# glibc's loader and libc once, those of N6 (/lib64, /lib/x86_64-linux-gnu): a rule of the law on
# a path names the only copy (AGENTS.md). Found in N15's normal boots (R7): with N6.4's law
# against /lib/x86_64-linux-gnu/libc.so.6, the loader went on to this tree's copy in /usr/lib.
# Here /lib64 is base-files' link into /usr, which the disk's folder wins over; kernel/run.sh
# gives N13's Linux the two files where N12 has them, through the same link.
rm "$DEST/usr/lib/x86_64-linux-gnu/libc.so.6" "$DEST/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2" \
  "$DEST/usr/lib64/ld-linux-x86-64.so.2"
# Where the packages' own scripts would have put something: nothing of it runs here.
rm -rf "$DEST/etc/init.d" "$DEST/etc/cron.daily" "$DEST/etc/logrotate.d" "$DEST/usr/share/doc" \
  "$DEST/usr/share/man" "$DEST/usr/share/lintian" "$DEST/usr/share/bug"
# ampliacion.md, X1: xterm's UXTerm is a script (uxterm), which Inicio cannot tell is of X11: from
# there it would open nothing. XTerm stays.
rm -f "$DEST/usr/share/applications/debian-uxterm.desktop"
tar -xf "$OUT/n13/generated.tar" -C "$DEST"
install -D -m 0755 "$OUT/n13/helix-kiosk" "$DEST/usr/bin/helix-kiosk"
# ampliacion.md, J1: Hélix's browser, its entry in Inicio and its icon.
install -D -m 0755 "$OUT/n13/helix-web" "$DEST/usr/bin/helix-web"
install -D -m 0644 "$K/helix-web/helix-web.desktop" "$DEST/usr/share/applications/helix-web.desktop"
install -D -m 0644 "$K/helix-web/helix-web.svg" "$DEST/usr/share/icons/hicolor/scalable/apps/helix-web.svg"
mkdir -p "$DEST/usr/share/helix/ui"
# Every file of the shell (its pages, styles, modules and their server, which imports the modules
# of each area, and its pictures: the wallpaper's helix, ampliacion.md Z1), but not the state a
# person keeps on the development machine (*.local.json).
for f in "$OUT"/n13/ui/*.html "$OUT"/n13/ui/*.css "$OUT"/n13/ui/*.js "$OUT"/n13/ui/*.py "$OUT"/n13/ui/*.json "$OUT"/n13/ui/*.png; do
  case "$f" in *.local.json) continue ;; esac
  cp "$f" "$DEST/usr/share/helix/ui/"
done
# F1 and T1: the checks they run inside Hélix, as the session's person (session_check.py).
install -D -m 0644 "$OUT/n13/ui/test/session_check.py" "$DEST/usr/share/helix/ui/test/session_check.py"
install -D -m 0644 "$K/n13-steps.sh" "$DEST/usr/share/helix/n13-steps.sh"
mkdir -p "$DEST/etc"
printf '127.0.0.1 localhost\n' > "$DEST/etc/hosts"
# Hito N15: a name not in /etc/hosts goes to DNS, /etc/resolv.conf's (N15's tree, on the same disk).
printf 'passwd: files\ngroup: files\nhosts: files dns\n' > "$DEST/etc/nsswitch.conf"
echo "[kernel] the desktop's tree: $(find "$DEST" -type f | wc -l) files, $(find "$DEST" -type l | wc -l) links, $(du -sm "$DEST" | cut -f1) MiB"
