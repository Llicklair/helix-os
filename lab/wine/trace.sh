#!/usr/bin/env bash
# Inside helix-wine-ref (lab/wine/Dockerfile), with /t mounted: Ubuntu 24.04's Wine runs two
# Windows console programs from /t/bin (winhello.exe, a small Rust program built for
# x86_64-pc-windows-gnu, and busybox-w64-FRP-6354-g5f09fb446.exe from frippery.org), and
# strace says what it asks Linux for (hito N9's research, docs/nucleo.md). A prefix that is
# not to be updated: what running one console program needs.
W=/usr/lib/wine/wine64
export WINEPREFIX=/tmp/pfx WINEDEBUG=-all HOME=/root
$W wineboot --init > /dev/null 2>&1
/usr/lib/wine/wineserver -w
echo disable > /tmp/pfx/.update-timestamp
echo "a b c" | $W /t/bin/winhello.exe uno dos > /t/winhello2-out.txt 2>&1; echo "exit $?" >> /t/winhello2-out.txt
/usr/lib/wine/wineserver -w
echo "a b c" | strace -f -qq -o /t/trace2.txt $W /t/bin/winhello.exe uno dos > /dev/null 2>&1
/usr/lib/wine/wineserver -w
strace -f -qq -o /t/trace3.txt $W /t/bin/busybox-w64-FRP-6354-g5f09fb446.exe sha256sum /t/bin/winhello.exe > /t/bb3-out.txt 2>&1
/usr/lib/wine/wineserver -w
du -sh /tmp/pfx > /t/prefix-size.txt
find /tmp/pfx -type l -printf '%p -> %l\n' > /t/prefix-links.txt
find /tmp/pfx | wc -l >> /t/prefix-size.txt
true
