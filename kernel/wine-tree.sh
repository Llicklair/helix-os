#!/usr/bin/env bash
# Hito N10 (docs/nucleo.md), inside the Hélix Live builder container (kernel/run.sh): Wine's tree
# for the disk, at DEST. Every file out of Wine's packages (kernel/wine-debs.txt), each one's
# SHA-256 checked (kernel/wine-files.txt), and the links; of the prefix Wine made
# (lab/wine/prefix.sh), every folder and the files the cases use (kernel/wine-prefix.txt); and
# Hélix's own: user 1000, helix, and the folder the cases run in, with the Windows programs.
# W2 (docs/ampliacion.md): and what Wine's windows use besides (kernel/w2-files.txt, the same
# format), the files of the people's prefix template the tests of W2 use (kernel/w2-prefix.txt;
# its folders, every one), and helix-wine (kernel/helix-wine.sh), at /usr/bin/helix-wine.
# N18: and what curl.exe uses besides (kernel/n18-files.txt, the same format), and of the prefix
# (kernel/n18-prefix.txt).
# W1: and what Wine's sound uses (kernel/w1-files.txt, the same format: winepulse.drv, mmdevapi...).
#   wine-tree.sh OUT DEST
set -euo pipefail
OUT=$1
DEST=$2
K=$(cd "$(dirname "$0")" && pwd)
rm -rf /tmp/wpk "$DEST" && mkdir -p /tmp/wpk "$DEST"
grep -v '^#' "$K/wine-debs.txt" | while read -r sha pool; do
  dpkg-deb -x "$OUT/packages/$(basename "$pool")" /tmp/wpk
done
grep -hv '^#' "$K/wine-files.txt" "$K/w2-files.txt" "$K/n18-files.txt" "$K/w1-files.txt" | while read -r first path target; do
  mkdir -p "$DEST$(dirname "$path")"
  if [ "$first" = link ]; then
    ln -sfn "$target" "$DEST$path"
    continue
  fi
  # A package of before the merge of /usr may have it at /lib.
  src=/tmp/wpk$path
  [ -e "$src" ] || src=/tmp/wpk${path#/usr}
  # Wine's zlib1.dll is what libwine's installer makes of libz-mingw-w64's (its postinst): the
  # same, with "Wine builtin DLL" and 16 zero bytes at byte 64.
  if [ "$path" = /usr/lib/x86_64-linux-gnu/wine/x86_64-windows/zlib1.dll ]; then
    mingw=/tmp/wpk/usr/x86_64-w64-mingw32/lib/zlib1.dll
    src=/tmp/zlib1.dll
    { head -c 64 "$mingw"; printf 'Wine builtin DLL'; head -c 16 /dev/zero; tail -c +97 "$mingw"; } > "$src"
  fi
  echo "$first  $src" | sha256sum -c --quiet -
  cp "$src" "$DEST$path"
done
python3 - "$OUT/wine/prefix.tar" "$K/wine-prefix.txt" "$K/w2-prefix.txt" "$K/n18-prefix.txt" "$DEST" << 'EOF'
import sys
import tarfile

tar_path, *listed, dest = sys.argv[1:]
wanted = {line.strip() for path in listed for line in open(path) if line.strip() and not line.startswith("#")}
with tarfile.open(tar_path) as t:
    members = [m for m in t.getmembers() if m.isdir() or m.name in wanted]
    missing = wanted - {m.name for m in members}
    if missing:
        sys.exit(f"wine-tree: not in Wine's prefix: {sorted(missing)}")
    # W2: the template's files are hard links to N10's prefix in the tar; one whose other name is
    # not wanted is written out with its content.
    t.extractall(dest, members=members, filter="tar")
EOF
mkdir -p "$DEST/etc" "$DEST/w/run" "$DEST/usr/bin"
# The accounts (ampliacion.md, U1): helix, the user of N10, and ana; /etc/shadow too, which
# kernel/run.sh gives to user 0 with 0600.
python3 /k/accounts.py "$DEST/etc" || exit 1
printf '127.0.0.1 localhost\n' > "$DEST/etc/hosts"
printf 'hola Hélix\n' > "$DEST/w/run/f.txt"
cp "$OUT/wine/windows-check.exe" "$OUT/wine/busybox.exe" "$DEST/w/"
# W2: what the .desktop files of Windows programs run.
cp "$K/helix-wine.sh" "$DEST/usr/bin/helix-wine" && chmod 755 "$DEST/usr/bin/helix-wine"
echo "[kernel] Wine's tree: $(find "$DEST" -type f | wc -l) files, $(find "$DEST" -type l | wc -l) links, $(du -sm "$DEST" | cut -f1) MiB"
