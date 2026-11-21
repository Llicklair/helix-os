#!/usr/bin/env bash
# Hito N13 (docs/nucleo.md): what the desktop's disk needs that is not a file of a package, made
# once in a plain Ubuntu 24.04 container (Linux as a tool of the development machine), as Wine's
# prefix is (lab/wine/prefix.sh), and kept in kernel/out/n13:
# - generated.tar: what the packages make when they are installed (their postinst and triggers),
#   made here by Ubuntu's own tools over the packages of kernel/n13-debs.txt, unpacked as the
#   disk has them, with the disk's date on every file: GLib's schemas, GIO's modules,
#   gdk-pixbuf's loaders, GTK's input methods, fontconfig's cache, the MIME database and
#   Python's bytecode;
# - helix-kiosk: kernel/helix-kiosk/kiosk.c, built against Ubuntu's WebKitGTK.
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD/kernel/out:/out" -v "$PWD/kernel:/k:ro" ubuntu:24.04 bash /k/n13-build.sh
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
MTIME=1793577600 # helixfs.py's date for every file
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends libglib2.0-bin fontconfig shared-mime-info python3.12 gcc libc6-dev pkg-config \
  libwebkit2gtk-4.1-dev > /dev/null 2>&1
mkdir -p /out/n13
gcc -O2 -Wall -Wextra -Werror -o /out/n13/helix-kiosk /k/helix-kiosk/kiosk.c \
  $(pkg-config --cflags --libs webkit2gtk-4.1 gtk+-3.0)
echo "[n13] helix-kiosk: $(sha256sum /out/n13/helix-kiosk | cut -d' ' -f1)"
# ampliacion.md, J1: Hélix's browser, against the same WebKitGTK.
gcc -O2 -Wall -Wextra -Werror -o /out/n13/helix-web /k/helix-web/web.c $(pkg-config --cflags --libs webkit2gtk-4.1 gtk+-3.0)
echo "[n13] helix-web: $(sha256sum /out/n13/helix-web | cut -d' ' -f1)"

T=/tmp/n13
rm -rf "$T" && mkdir -p "$T"
# The fifth batch's programs too (kernel/apps/*.txt): what they make when installed goes here.
{ cat /k/n13-debs.txt; cat /k/apps/*.txt 2> /dev/null || true; } | grep -v '^#' | grep . | while read -r sha pool; do
  file=/out/packages/$(basename "$pool")
  echo "$sha  $file" | sha256sum -c --quiet -
  dpkg-deb -x "$file" "$T"
done
find "$T" -exec touch -h -d "@$MTIME" {} +
find "$T" | sort > /tmp/before
LIB=$T/usr/lib/x86_64-linux-gnu
# The fifth batch's own defaults (O1: the calculator downloads nothing, R9), beside the schemas.
for f in /k/apps/*.gschema.override; do
  [ -f "$f" ] && cp "$f" "$T/usr/share/glib-2.0/schemas/90_helix-$(basename "$f")"
done
glib-compile-schemas "$T/usr/share/glib-2.0/schemas"
/usr/lib/x86_64-linux-gnu/glib-2.0/gio-querymodules "$LIB/gio/modules"
# (Against the tree's own libraries: O1's SVG loader needs librsvg, which only the tree has.)
GDK_PIXBUF_MODULEDIR=$LIB/gdk-pixbuf-2.0/2.10.0/loaders LD_LIBRARY_PATH=$LIB /usr/lib/x86_64-linux-gnu/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders \
  | sed "s#$T##g" > "$LIB/gdk-pixbuf-2.0/2.10.0/loaders.cache"
/usr/lib/x86_64-linux-gnu/libgtk-3-0t64/gtk-query-immodules-3.0 "$LIB"/gtk-3.0/3.0.0/immodules/*.so \
  | sed "s#$T##g" > "$LIB/gtk-3.0/3.0.0/immodules.cache"
# The modules' cache of GIO names them by file, not by path: it is the same on the disk.
fc-cache -s -y "$T"
update-mime-database "$T/usr/share/mime"
# J1: the authorities GnuTLS trusts, one file, as ca-certificates' postinst makes it
# (update-ca-certificates): /etc/ca-certificates.conf names them all, and the bundle is each, in
# that order, ending with a newline.
if [ -d "$T/usr/share/ca-certificates" ]; then
  (cd "$T/usr/share/ca-certificates" && find . -type f -name '*.crt' | sed 's#^\./##' | LC_ALL=C sort) > "$T/etc/ca-certificates.conf"
  mkdir -p "$T/etc/ssl/certs"
  while read -r crt; do sed -e '$a\' "$T/usr/share/ca-certificates/$crt"; done < "$T/etc/ca-certificates.conf" \
    > "$T/etc/ssl/certs/ca-certificates.crt"
  echo "[n13] the authorities' bundle: $(grep -c . "$T/etc/ca-certificates.conf") of them"
fi
# Bytecode that never looks at its source's date (PEP 552): the same on any disk.
python3.12 -m compileall -q -j 0 --invalidation-mode unchecked-hash -d /usr/lib/python3.12 "$T/usr/lib/python3.12" > /dev/null
find "$T" | sort > /tmp/after
comm -13 /tmp/before /tmp/after | sed "s#^$T/##" > /tmp/made
# A cache that existed in a package (none should) would not be in the list: say so.
for f in usr/share/glib-2.0/schemas/gschemas.compiled usr/lib/x86_64-linux-gnu/gio/modules/giomodule.cache; do
  grep -qx "$f" /tmp/made || echo "[n13] $f was in a package already" >&2
done
find "$T" -exec touch -h -d "@$MTIME" {} +
(cd "$T" && tar --sort=name --owner=0 --group=0 --numeric-owner --no-recursion -cf /out/n13/generated.tar -T /tmp/made)
echo "[n13] generated: $(grep -c . /tmp/made) files and folders, $(du -k /out/n13/generated.tar | cut -f1) KiB"
sed 's/^/  /' /tmp/made | grep -v -e '/__pycache__/.' -e '/mime/.' | awk 'NR <= 40'
