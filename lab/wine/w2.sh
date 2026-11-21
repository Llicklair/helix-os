#!/usr/bin/env bash
# W2's research (docs/ampliacion.md), like hito N10's (n10.sh): what the programs of W2 open, for
# the disk's tree. Inside helix-w2-ref (this folder's Dockerfile) as root, with kernel/out at /o
# (its w2-host/trace.txt, from STRACE=1 bash kernel/w2-host.sh, its wine/prefix.tar and its
# packages), the kernel folder at /k and this one at /l. Writes /o/w2-research/.
#
#   w2.sh paths   paths.txt (every path the traced run touched, made absolute, paths.py);
#                 system.txt (those of the machine, without the test's own: the person's home,
#                 /tmp, /proc, the harness, Python and serve.py, and ours: helix-wine, BusyBox,
#                 windows-check); prefix.txt (those of the prefix template, as tar names);
#                 candidates.txt (the smallest tree of system.txt, mintree.py, without what
#                 kernel/wine-files.txt has and without glibc and its loader, N6's, once on the
#                 disk: "file PATH" and "link PATH TARGET"); packages.txt (packages.sh: the package
#                 of each file); and new.txt, the packages kernel/wine-debs.txt has not, in any
#                 version
#   w2.sh lists   with kernel/wine-debs.txt and its packages in /o/packages: w2-files.txt, each
#                 candidate with its SHA-256 as the file is in the package of kernel/wine-debs.txt
#                 ("SHA256 PATH", "link PATH TARGET"), and w2-prefix.txt
set -u
OUT=/o/w2-research
T=/usr/lib/helix/wine-prefix
case "${1:-}" in
  paths)
    rm -rf "$OUT" && mkdir -p "$OUT"
    tar -C / -xf /o/wine/prefix.tar
    # What Wine reached through its drives (dosdevices/z: is /, c: is drive_c), and the person's
    # prefix (~/.wine, whose files are links to the template's), as the paths they are.
    # Not what serve.py, the shells and BusyBox did (helix-wine's own work: its cp -Rs looks at
    # every file of the template; on Hélix /bin/sh is BusyBox, on Ubuntu dash): a process's lines
    # go while its program is one of them. strace's first process is serve.py's Python.
    awk '
      match($0, /^[0-9]+ +execve\("[^"]*"/) {
        split($0, w, " "); pid = w[1]
        prog = substr($0, RSTART, RLENGTH); sub(/^[0-9]+ +execve\("/, "", prog); sub(/"$/, "", prog)
        shell[pid] = (prog ~ /(busybox|dash|\/sh|python3[.0-9]*)$/)
      }
      NR == 1 { split($0, w, " "); shell[w[1]] = 1 }
      # A thread or a child is what its parent is, until it runs another program.
      /(clone|clone3|vfork|fork)(\(| resumed)/ && match($0, /= [0-9]+$/) {
        split($0, w, " "); shell[substr($0, RSTART + 2) + 0] = shell[w[1]]
      }
      { split($0, w, " "); if (!shell[w[1]]) print }
    ' /o/w2-host/trace.txt > /tmp/trace.txt
    python3 /l/paths.py --cwd /wine /tmp/trace.txt \
      | sed -e 's|^/wine/\.wine/dosdevices/z:/|/|' -e 's|^/wine/\.wine/dosdevices/c:|/wine/.wine/drive_c|' > /tmp/paths.txt
    sed -n 's|^/wine/\.wine/drive_c/|drive_c/|p' /tmp/paths.txt | while read -r rel; do
      [ -f "$T/$rel" ] && echo "$T/$rel"
    done | cat /tmp/paths.txt - | sort -u > "$OUT/paths.txt"
    grep "^$T/" "$OUT/paths.txt" | sed "s|^/||" | sort -u > "$OUT/prefix.txt"
    # The template's registry and its version are read by helix-wine, not Wine.
    for f in .helix-template .update-timestamp system.reg user.reg userdef.reg; do echo "${T#/}/$f"; done >> "$OUT/prefix.txt"
    sort -u -o "$OUT/prefix.txt" "$OUT/prefix.txt"
    grep -v -e "^$T" -e '^/wine' -e '^/tmp' -e '^/proc' -e '^/dev' -e '^/sys' -e '^/o/' -e '^/k/' -e '^/ui' \
      -e '^/apps' -e '^/out' -e '^/w/' -e 'python3' -e '^/usr/lib/python' -e '^/usr/bin/helix-wine' \
      -e '^/usr/bin/busybox' -e '^/etc/passwd' -e '^/etc/group' -e '^/etc/ld.so' -e '^/run'       -e '^/etc/hosts$' -e '^/etc/mtab$' -e '^/etc/nsswitch.conf$' -e '^/etc/resolv.conf$' "$OUT/paths.txt" \
      | grep '^/' > "$OUT/system.txt"
    rm -rf /min && python3 /l/mintree.py "$OUT/system.txt" /min
    (cd /min && find . \( -type f -o -type l \) | sed 's|^\.||' | sort) | while read -r p; do
      case "$p" in
        /usr/lib/x86_64-linux-gnu/libc.so.6 | /usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2 | /lib64* | /usr/lib64*) continue ;;
        # Ubuntu's /lib, /bin and /sbin are links into /usr: Hélix's disk keeps folders there.
        /lib | /bin | /sbin) continue ;;
      esac
      if grep -q " $p\$" /k/wine-files.txt || grep -q "^link $p " /k/wine-files.txt; then continue; fi
      if [ -L "/min$p" ]; then echo "link $p $(readlink "/min$p")"; else echo "file $p"; fi
    done > "$OUT/candidates.txt"
    grep '^file ' "$OUT/candidates.txt" | awk '{print "." $2}' > "$OUT/files-paths.txt"
    bash /l/packages.sh "$OUT/files-paths.txt" > "$OUT/packages.txt"
    awk '{print $2}' "$OUT/packages.txt" | sort -u | while read -r pv; do
      pkg=${pv%%=*}
      grep -q "/${pkg}_" /k/wine-debs.txt || echo "$pv"
    done > "$OUT/new.txt"
    echo "w2 research: $(wc -l < "$OUT/paths.txt") paths, $(wc -l < "$OUT/system.txt") of the machine, $(wc -l < "$OUT/prefix.txt") of the template; $(wc -l < "$OUT/candidates.txt") files and links new to Wine's tree; packages new to it: $(tr '\n' ' ' < "$OUT/new.txt")"
    du -sh /min | sed 's/^/the smallest tree, with what N10 has: /'
    ;;
  lists)
    rm -rf /tmp/wpk && mkdir -p /tmp/wpk
    grep -v '^#' /k/wine-debs.txt | while read -r sha pool; do
      dpkg-deb -x "/o/packages/$(basename "$pool")" /tmp/wpk
    done
    bad=0
    while read -r kind p target; do
      if [ "$kind" = link ]; then
        echo "link $p $target"
        continue
      fi
      src=/tmp/wpk$p
      [ -e "$src" ] || src=/tmp/wpk${p#/usr}
      if [ ! -f "$src" ]; then
        echo "not in the packages of kernel/wine-debs.txt: $p" >&2
        bad=1
        continue
      fi
      echo "$(sha256sum "$src" | cut -d' ' -f1) $p"
    done < "$OUT/candidates.txt" > "$OUT/w2-files.txt"
    cp "$OUT/prefix.txt" "$OUT/w2-prefix.txt"
    echo "w2 lists: $(grep -vc '^link' "$OUT/w2-files.txt") files and $(grep -c '^link' "$OUT/w2-files.txt") links; $(wc -l < "$OUT/w2-prefix.txt") of the template"
    exit $bad
    ;;
  *)
    sed -n '2,20p' "$0"
    exit 2
    ;;
esac
