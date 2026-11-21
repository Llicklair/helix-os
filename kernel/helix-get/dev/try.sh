#!/usr/bin/env bash
# helix-get on Linux, before Hélix (ampliacion.md, A3): the same steps as kernel/a3.sh's boot, in the
# Hélix Live builder container, against the test archive (kernel/out/a3, from kernel/a3-archive.sh)
# served at 127.0.0.1:8080, with Ubuntu's gpgv, and kernel.py standing in for the kernel's
# proposals and the person. Then every package of kernel/out/packages unpacked by helix-get and by
# dpkg-deb, and the two trees compared. helix-get built with its `dev` feature and copied to
# kernel/out/helix-get-dev:
#   MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W)/kernel/out:/out" -v "$(pwd -W)/kernel:/k:ro" helix-os-builder bash /k/helix-get/dev/try.sh
set -uo pipefail
G=/out/helix-get-dev
fail=0
bad() {
  echo "[try] FAIL: $*"
  fail=1
}
cd /out/a3/archive && python3 -m http.server 8080 --bind 127.0.0.1 > /tmp/served.log 2>&1 &
server=$!
P=/tmp/proposals && rm -rf "$P" && mkdir -p "$P"
python3 /k/helix-get/dev/kernel.py "$P" "r,a" > /tmp/kernel.log 2>&1 &
kernel=$!
sleep 1
export HELIX_GET_PROPOSALS=$P HELIX_GET_SYSTEM=/tmp/system
printf 'Package: libc6\nVersion: 2.39-0ubuntu8.6\nArchitecture: amd64\n\n' > /tmp/system
mkdir -p /tmp/a3 && cp /out/a3/key.gpg /tmp/a3/key.gpg
for m in bueno firma-mala deb-malo; do
  echo "deb [signed-by=/tmp/a3/key.gpg] http://127.0.0.1:8080/$m noble main" > "/tmp/a3/$m.list"
done
run() { # name, then helix-get's arguments
  local name=$1
  shift
  "$G" "$@" > "/tmp/$name.out" 2>&1
  echo $? > "/tmp/$name.code"
  sed "s/^/  [$name] /" "/tmp/$name.out"
}
home() { find /root -path /root/.cache -prune -o -print | sort; }
home > /tmp/before
run sig --fuentes /tmp/a3/firma-mala.list instalar hello
[ "$(cat /tmp/sig.code)" != 0 ] && grep -q "signature is not good" /tmp/sig.out || bad "A3.2: a bad signature"
run deb --fuentes /tmp/a3/deb-malo.list instalar hello
[ "$(cat /tmp/deb.code)" != 0 ] && grep -q "signed index says" /tmp/deb.out || bad "A3.3: a changed package"
home > /tmp/after
diff /tmp/before /tmp/after || bad "A3.2/A3.3: the home changed"
run no --fuentes /tmp/a3/bueno.list instalar hello
[ "$(cat /tmp/no.code)" != 0 ] && grep -q "rejected" /tmp/no.out || bad "A3.4: rejected"
home > /tmp/after
diff /tmp/before /tmp/after || bad "A3.4: the home changed"
run yes --fuentes /tmp/a3/bueno.list instalar hello
[ "$(cat /tmp/yes.code)" = 0 ] || bad "A3.1: install"
said=$(PATH=/root/.local/bin:$PATH hello 2>&1)
echo "  [hello] $said"
[ "$said" = "$(cat /out/a3/linux-hello.txt)" ] || bad "A3.1: hello said $said"
run list lista
run search --fuentes /tmp/a3/bueno.list buscar "GNU hello"
grep -q "^hello 2.10-3build1helix1 - example package based on GNU hello \[installed\]" /tmp/search.out || bad "buscar"
run quit quitar hello
[ "$(cat /tmp/quit.code)" = 0 ] || bad "A3.5: quitar"
home > /tmp/after
diff /tmp/before /tmp/after || bad "A3.5: the home is not as before"
sed "s/^/  [kernel] /" /tmp/kernel.log
cat "$P/listing" | sed "s/^/  [listing] /"
kill $server $kernel 2> /dev/null

# Every package of the disk, unpacked by helix-get and by dpkg-deb: the same files, links and modes.
n=0
for deb in /out/packages/*.deb /out/a3dev/*.deb; do
  [ -f "$deb" ] || continue
  rm -rf /tmp/x1 /tmp/x2 && mkdir -p /tmp/x1 /tmp/x2
  "$G" desempaquetar "$deb" /tmp/x1 > /tmp/x.out 2>&1 || {
    bad "$deb: $(cat /tmp/x.out)"
    continue
  }
  dpkg-deb -x "$deb" /tmp/x2
  # Contents and links the same; modes as helix-get gives them (no setuid, the owner may read).
  if ! diff -r --no-dereference /tmp/x1 /tmp/x2 > /tmp/x.diff 2>&1; then
    bad "$deb: not what dpkg-deb unpacks: $(head -5 /tmp/x.diff)"
    continue
  fi
  # The same files may run (helix-get drops setuid and setgid, and lets the owner read).
  a=$(cd /tmp/x1 && find . -type f -perm -u+x | sort | md5sum)
  b=$(cd /tmp/x2 && find . -type f -perm -u+x | sort | md5sum)
  [ "$a" = "$b" ] || bad "$deb: not the same files may run"
  n=$((n + 1))
done
echo "[try] $n packages unpacked as dpkg-deb unpacks them"
[ "$fail" = 0 ] && echo "[try] PASS" || echo "[try] FAIL"
