#!/usr/bin/env bash
# ampliacion.md, O1: how kernel/apps/o1.txt was made, as kernel/n13-debs.sh made N13's list. In a
# plain Ubuntu 24.04 container (Linux as a tool of the development machine), apt installs O1's
# programs (GNOME's text editor and calculator, the session bus, dbus-send for the test, and
# gdk-pixbuf's SVG loader for their symbolic icons), kernel/o1-host.py runs the test's steps with
# them on helix-display, under strace, and the list is the packages that own a file they opened,
# but those already in kernel/n13-debs.txt and those of N6 and N8 (glibc, OpenSSL, coreutils,
# BusyBox), as the SHA-256 and the place in the archive apt's index says. The probe's own tools
# (strace, and Python with GTK 3 for o1-host.py's window, which stands for the desktop) are not
# traced. The files opened that no package owns go to stderr. kernel/o1-host.sh builds Hélix's two
# programs first (kernel/out/o1-host).
#   bash kernel/o1-host.sh
#   MSYS_NO_PATHCONV=1 docker run --rm --cap-add SYS_PTRACE -v "$(pwd -W):/src:ro" ubuntu:24.04 bash /src/kernel/o1-debs.sh > kernel/apps/o1.txt
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
ROOTS="gnome-text-editor gnome-calculator dbus-daemon dbus-bin librsvg2-common"
apt-get update -q > /dev/null
# DejaVu as on the disk (N13's), so that the programs open the fonts they will have there.
apt-get install -y -q --no-install-recommends $ROOTS fonts-dejavu-core strace python3 python3-gi gir1.2-gtk-3.0 \
  libglib2.0-bin > /dev/null 2>&1
python3 /src/kernel/o1-host.py schemas /src/kernel/apps > /dev/null
mkdir -p /tmp/probe /tmp/out && chmod 777 /tmp/probe /tmp/out
cp /src/kernel/out/o1-host/helix-display /src/kernel/out/o1-host/helix-session /tmp/out/
su ubuntu -s /bin/sh -c "O1_PROBE=/tmp/probe python3 -u /src/kernel/o1-host.py /tmp/out/helix-display /tmp/out/helix-session /tmp/out" >&2 \
  || echo "[o1-debs] not every check of the probe passed" >&2
# What they opened, but their own files (the home, the run folder), the kernel's (/proc, /dev,
# /sys), and the activation files dbus-daemon reads of every package installed
# (/usr/share/dbus-1/services: systemd's, dconf's...): nothing is started by activation in O1.
cat /tmp/probe/*.trace | grep 'openat(' | grep -v ' = -1 ' | grep -o '"/[^"]*"' | tr -d '"' \
  | grep -v -e '^/tmp/' -e '^/proc/' -e '^/dev/' -e '^/sys/' -e '^/usr/share/dbus-1/services/' | sort -u > /tmp/opened
: > /tmp/owners
while read -r path; do
  # A folder is every package's that has a file in it (dbus-daemon reads /usr/share/dbus-1/services,
  # GTK /usr/share/icons): it comes with the packages that put the files there.
  [ -d "$path" ] && continue
  owner=$(dpkg -S "$path" 2> /dev/null || dpkg -S "$(realpath -m "$path")" 2> /dev/null || dpkg -S "/usr$path" 2> /dev/null || true)
  if [ -n "$owner" ]; then
    # "pkg-a, pkg-b: /path" when two packages share a folder.
    echo "$owner" | head -1 | cut -d: -f1 | tr ',' '\n' | tr -d ' ' | tee -a /tmp/owners | sed "s|\$| $path|" >> /tmp/why
  else
    echo "not in a package: $path" >&2
  fi
done < /tmp/opened
# The roots themselves, whatever the trace saw: the programs and their .desktop files.
for r in $ROOTS; do echo "$r" >> /tmp/owners; done
# GSettings' schemas, as N13 found (2026-11-14): the programs open only the compiled file, which
# n13-build.sh makes from the schemas of the packages on the disk; GTK 4's file chooser asks for
# org.gtk.gtk4.Settings.FileChooser (libgtk-4-common), and GLib stops a program whose schema is
# not there. So: the owners of the schemas the probe had, but its own tools'.
for f in /usr/share/glib-2.0/schemas/*.xml; do dpkg -S "$f" 2> /dev/null | cut -d: -f1 | tr ',' '\n' | tr -d ' '; done \
  | grep -v -x -e libglib2.0-bin -e python3-gi | sort -u | tee -a /tmp/owners | sed 's/$/ (a schema)/' >> /tmp/why
# Spell checking: enchant (on the disk since N13) loads aspell's and hunspell's libraries, but there
# is no dictionary on the disk, and the editor goes on without them.
sed -i -e '/^libaspell15$/d' -e '/^libhunspell-1.7-0$/d' -e '/^hunspell-en-us$/d' /tmp/owners
grep -o 'pool/[^ ]*' /src/kernel/n13-debs.txt | xargs -n1 basename | sed 's/_.*//' | sort -u > /tmp/n13
echo "# ampliacion.md, O1: the packages of Ubuntu 24.04 whose files GNOME's editor and calculator, the"
echo "# session bus and dbus-send open, as kernel/o1-debs.sh found them ($(date -u +%F)), but N13's: SHA-256"
echo "# and where each is in the archive."
sort -u /tmp/owners | sed 's/:amd64$//' | sort -u | while read -r name; do
  case "$name" in libc6 | libssl3t64 | coreutils | busybox-static) continue ;; esac
  grep -qx "$name" /tmp/n13 && continue
  version=$(dpkg-query -W -f '${Version}' "$name")
  apt-cache show "$name=$version" | awk '/^SHA256: / { sha = $2 } /^Filename: / { file = $2 } /^$/ { exit } END { print sha, file }'
done
echo "[o1-debs] $(wc -l < /tmp/opened) files opened, $(sort -u /tmp/owners | wc -l) packages own them" >&2
# Each package, and the first file of it that was opened.
sort -u -k1,1 /tmp/why | sed 's/^/[o1-debs] why: /' >&2
