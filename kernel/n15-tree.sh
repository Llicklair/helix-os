#!/usr/bin/env bash
# Hito N15 (docs/nucleo.md), inside the Hélix Live builder container (kernel/run.sh): the network
# test's tree, at DEST, for the disk (helixfs.py --import-disk, as N13's) and for kernel/n15.sh's
# Linux (out/n15-root). Every file of the packages of kernel/n15-debs.txt (Python 3.12), each
# package's SHA-256 checked, and of glibc's and OpenSSL's as kernel/run.sh fixed them (LIBC_DEB,
# LIBSSL_DEB), with glibc's loader and libc where the disk has them (/lib64, /lib); BusyBox, the same
# file as on the boot partition; and Hélix's own: the steps of the test, what httpd serves
# (kernel/n15.py files), and the names: /etc/resolv.conf (the DNS server outside, 10.0.2.2), and
# /etc/hosts and /etc/nsswitch.conf as N13's tree has them. A file N13's tree has too is the same.
#   n15-tree.sh OUT DEST
set -euo pipefail
OUT=$1
DEST=$2
K=$(cd "$(dirname "$0")" && pwd)
rm -rf "$DEST" && mkdir -p "$DEST"
grep -v '^#' "$K/n15-debs.txt" | while read -r sha pool; do
  file=$OUT/packages/$(basename "$pool")
  echo "$sha  $file" | sha256sum -c --quiet -
  dpkg-deb -x "$file" "$DEST"
done
dpkg-deb -x "$OUT/packages/$LIBC_DEB" "$DEST"
dpkg-deb -x "$OUT/packages/$LIBSSL_DEB" "$DEST"
# What n13-tree.sh leaves out, left out here too.
rm -rf "$DEST/etc/init.d" "$DEST/etc/cron.daily" "$DEST/etc/logrotate.d" "$DEST/usr/share/doc" \
  "$DEST/usr/share/man" "$DEST/usr/share/lintian" "$DEST/usr/share/bug"
# glibc's loader and libc once, where the disk has them since N6 (/lib64, /lib/x86_64-linux-gnu,
# programs): a rule of the law on a path names the only copy (AGENTS.md). The programs name the
# loader at /lib64, which Ubuntu makes a link into /usr (base-files).
mkdir -p "$DEST/lib64" "$DEST/lib/x86_64-linux-gnu"
mv "$DEST/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2" "$DEST/lib64/"
mv "$DEST/usr/lib/x86_64-linux-gnu/libc.so.6" "$DEST/lib/x86_64-linux-gnu/"
chmod 0755 "$DEST/lib64/ld-linux-x86-64.so.2" "$DEST/lib/x86_64-linux-gnu/libc.so.6"
rm "$DEST/usr/lib64/ld-linux-x86-64.so.2" && rmdir "$DEST/usr/lib64"
install -D -m 0755 "$OUT/esp/HELIX/PROGRAMS/busybox" "$DEST/usr/bin/busybox"
install -D -m 0644 "$K/n15-steps.sh" "$DEST/usr/share/helix/n15-steps.sh"
python3 "$K/n15.py" files "$DEST/usr/share/helix/www"
mkdir -p "$DEST/etc"
printf 'nameserver 10.0.2.2\n' > "$DEST/etc/resolv.conf"
printf '127.0.0.1 localhost\n' > "$DEST/etc/hosts"
printf 'passwd: files\ngroup: files\nhosts: files dns\n' > "$DEST/etc/nsswitch.conf"
echo "[kernel] the network test's tree: $(find "$DEST" -type f | wc -l) files, $(find "$DEST" -type l | wc -l) links, $(du -sm "$DEST" | cut -f1) MiB"
