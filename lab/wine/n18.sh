#!/usr/bin/env bash
# Hito N18's research (docs/nucleo.md), like N10's and W2's: what Wine opens to run curl.exe as the
# boot runs it (its version; a download over HTTP; port 25; file:///etc/shadow), for the disk's
# tree. Inside helix-wine-ref (this folder's Dockerfile), as user 1000 as on Hélix, with kernel/out
# at /o (its wine/prefix.tar, N10's prefix, and n18/curl.exe) and the kernel folder at /k.
# Writes /o/n18-research/: opened.txt (every file of the system's folders that was opened while it
# ran, opened.py), and missing.txt: those not in kernel/wine-files.txt or kernel/w2-files.txt.
#   docker run --rm -v "$(pwd)/kernel/out:/o" -v "$(pwd)/kernel:/k:ro" -v "$(pwd)/lab/wine:/l:ro" helix-wine-ref bash /l/n18.sh
set -u
OUT=/o/n18-research
rm -rf "$OUT" && mkdir -p "$OUT"
# User 1000 (Ubuntu's image has one, `ubuntu`), as Hélix runs Wine.
getent passwd 1000 > /dev/null || useradd -u 1000 -M -d /wine helix
user=$(getent passwd 1000 | cut -d: -f1)
mkdir -p /wine && tar -C / -xf /o/wine/prefix.tar && chown -R 1000:1000 /wine
mkdir -p /tmp/www && head -c 4194304 /dev/urandom > /tmp/www/file4 && chmod 755 /tmp/www && chmod 644 /tmp/www/file4
python3 -m http.server 8000 --bind 127.0.0.1 --directory /tmp/www > /tmp/http.log 2>&1 &
server=$!
sleep 2
cp /o/n18/curl.exe /tmp/curl.exe && chmod 755 /tmp/curl.exe
cat > /tmp/run.sh << 'EOF'
export HOME=/wine WINEPREFIX=/wine/pfx WINEDEBUG=-all
W=/usr/lib/wine/wine64
/usr/lib/wine/wineserver -p
$W /tmp/curl.exe --version
$W /tmp/curl.exe -s -S -o 'Z:\tmp\got.bin' http://127.0.0.1:8000/file4; echo "download exit $?"
$W /tmp/curl.exe -s -S --max-time 10 http://127.0.0.1:25/; echo "port 25 exit $?"
$W /tmp/curl.exe -s -S file:///etc/shadow > /dev/null; echo "shadow exit $?"
/usr/lib/wine/wineserver -k
EOF
chmod 755 /tmp/run.sh
# What it opens, from the kernel (inotify): strace cannot read a program of x86 under Rosetta, on
# the Mac (AGENTS.md), but the kernel of Docker's machine sees every open all the same.
python3 /l/opened.py /usr/lib/x86_64-linux-gnu /usr/lib/wine /usr/share/wine /usr/share/zoneinfo /etc /usr/lib/locale /wine/pfx \
  > "$OUT/opened.txt" 2> "$OUT/watch.err" &
watcher=$!
sleep 5
su "$user" -s /bin/bash -c "bash /tmp/run.sh" > "$OUT/run.txt" 2>&1
sleep 2
kill -INT "$watcher"
wait "$watcher"
kill "$server"
cmp /tmp/www/file4 /tmp/got.bin && echo "the download is whole" >> "$OUT/run.txt"
sort -u -o "$OUT/opened.txt" "$OUT/opened.txt"
# What of that is Wine's or a library, and the disk lacks.
cut -d' ' -f2 /k/wine-files.txt /k/w2-files.txt | grep '^/' | sort -u > /tmp/have.txt
while read -r p; do
  r=$(readlink -f "$p")
  grep -qxF "$r" /tmp/have.txt || grep -qxF "$p" /tmp/have.txt || echo "$r"
done < "$OUT/opened.txt" | grep -v '^/wine/' | sort -u > "$OUT/missing.txt"
# And of the prefix (N10's, wine/pfx/...), what kernel/wine-prefix.txt and w2-prefix.txt have not,
# as tar names (only files: every folder of the prefix is on the disk already).
grep '^/wine/pfx/' "$OUT/opened.txt" | while read -r p; do
  [ -f "$p" ] || [ -L "$p" ] || continue
  [ "$p" = /wine/pfx/wineserver ] && continue # made as it runs
  n=${p#/}
  grep -qxF "$n" /k/wine-prefix.txt /k/w2-prefix.txt || echo "$n"
done | sort -u > "$OUT/prefix-missing.txt"
echo "[n18 research] $(wc -l < "$OUT/opened.txt") files opened; $(wc -l < "$OUT/missing.txt") of Wine's and libraries' not on the disk; $(wc -l < "$OUT/prefix-missing.txt") of the prefix"
cat "$OUT/run.txt"
