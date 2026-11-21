#!/usr/bin/env bash
# ampliacion.md, A3: installing programs of Ubuntu, on Hélix. Runs inside the Hélix Live builder
# container, with kernel/out at /out and the kernel folder at /k, after the disk is made and the
# test archive is in /out/a3 (kernel/a3-archive.sh; kernel/run.sh makes it with ONLY=A3).
#
# The container serves the test archive at 127.0.0.1:8080, which the machine reaches at
# 10.0.2.2:8080 on QEMU's user network. The host makes home.img, the data volume of V1, with /ana
# (ana's, 0700). Hélix boots once with the sealed disk, the data volume, the network and QEMU's
# virtio keyboard (kbd0), with the boot file a3.boot (tests_a3.rs), what hello says on Linux
# (a3.hello) and the SHA-256 of hello and its library (a3.hashes); a3.py plays the person. The
# boot's own checks have to pass; then the host reads home.img with its own code, and the sealed
# disk has to be the same, byte for byte.
#   bash /k/a3.sh                     (A3_TIMEOUT: the boot cut at so many seconds, 3600)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-a3
HOME_IMG=/tmp/a3-home.img
LIMIT=${A3_TIMEOUT:-3600}
fail=0
bad() {
  echo "[a3] $*"
  fail=1
}
[ -f "$OUT/a3/hashes.txt" ] || {
  echo "[a3] no test archive in $OUT/a3 (kernel/a3-archive.sh)"
  exit 1
}
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 --folder /ana --owner /ana=1001:1001:0700 || exit 1
sealed_before=$(sha256sum < "$OUT/disk.img")
(cd "$OUT/a3/archive" && exec python3 -u -m http.server 8080 --bind 127.0.0.1) > /tmp/a3-served.log 2>&1 &
server=$!
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/a3.boot"
cp "$OUT/a3/linux-hello.txt" "$ESP/HELIX/PROGRAMS/a3.hello"
cp "$OUT/a3/hashes.txt" "$ESP/HELIX/PROGRAMS/a3.hashes"
cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-a3.fd
rm -f /tmp/qmp-a3.sock "$OUT/a3-serial.log"
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-a3.fd \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on \
  -drive if=none,id=home,format=raw,file=$HOME_IMG \
  -device virtio-blk-pci,drive=home,disable-legacy=on \
  -device virtio-keyboard-pci,id=kbd0,disable-legacy=on \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0,id=net0,disable-legacy=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/a3-serial.log -qmp unix:/tmp/qmp-a3.sock,server=on,wait=off &
qemu=$!
python3 /k/a3.py person /tmp/qmp-a3.sock "$OUT/a3-serial.log" "$LIMIT" || bad "the person could not do their part"
wait $qemu
code=$?
kill "$server" 2> /dev/null
wait "$server" 2> /dev/null
grep -a "HELIX-KERNEL: A3\|HELIX-A3\|HELIX-PERSON\|approvals\|refused\|HELIX-KERNEL: PASS\|HELIX-KERNEL: FAIL\|not in Hélix yet" "$OUT/a3-serial.log" |
  sed "s/\r//; s/^/  /"
echo "[a3] what the archive served:"
sed "s/^/  /" /tmp/a3-served.log
echo "[a3] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/a3-serial.log"; then
  bad "Hélix's boot did not pass"
fi
# The host reads the data volume with its own code: good, nothing of helix-get's in ana's home, and
# none of hello's SHA-256 in the list of approvals.
rm -rf /tmp/a3tree
if python3 /k/helixfs.py --check "$HOME_IMG" --tree /tmp/a3tree > /tmp/a3check; then
  sed "s/^/  [host] /" /tmp/a3check
  (cd /tmp/a3tree && find . | sort | sed "s/^/  [host] /")
  left=$(find /tmp/a3tree/ana -mindepth 1 | sed "s#^/tmp/a3tree##" | tr '\n' ' ')
  [ -z "$left" ] && echo "[a3] the host: ana's home is empty, as before" || bad "the host: left in ana's home: $left"
  for sha in $(cut -d' ' -f2 "$OUT/a3/hashes.txt"); do
    if grep -q "$sha" /tmp/a3tree/.helix/programs 2> /dev/null; then
      bad "the host: $sha is still in /home/.helix/programs"
    fi
  done
  lines=$(grep -c . /tmp/a3tree/.helix/programs 2> /dev/null)
  echo "[a3] the host: /home/.helix/programs has ${lines:-no} line(s), none of hello's"
else
  bad "the host says the data volume is not good: $(cat /tmp/a3check)"
fi
[ "$(sha256sum < "$OUT/disk.img")" = "$sealed_before" ] && echo "[a3] the sealed disk, the same byte for byte" ||
  bad "the sealed disk changed"
[ "$fail" = 0 ] && echo "[a3] PASS" || echo "[a3] FAIL"
[ "$fail" = 0 ]
