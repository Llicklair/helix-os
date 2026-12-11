#!/usr/bin/env bash
# docs/nucleo.md, N19: updating without fear on Hélix's own kernel. Runs inside the Hélix Live
# builder container, with kernel/out at /out and the kernel folder at /k, after kernel/n19-host.sh
# built the three versions into out/n19/v1, v2 and v3 (each its sealed disk, its kernel with that
# seal, and its loader; version 3's screen service broken, HELIX_BROKEN=screen).
#
# 0. The installed disk, by the installer's own code (helix-install --image): version 1 in slot A,
#    nuria its person (N19.1); and the update disks (helix-install --make-update): version 2,
#    version 3, version 1 again (not newer), and version 3 with a byte of its kernel changed.
# 1. Version 1: nuria's first boot learns; a note; helix-update with version 2, approved (n19.py
#    first). The host: B has version 2's image, A untouched, the state says B with 3 tries.
# 2. Version 2 on trial: it watches with what was learned, comes up well, and is the good one;
#    the three refusals (n19.py second). The host: A untouched (N19.6), her note and what
#    helix-update said, from the data volume.
# 3. Version 2 again, without counting; version 3 into A (n19.py third). The host: B untouched.
# 4. The machine restarting itself: version 3 three times, then back on version 2 (n19.py back);
#    the host: the state, «Acerca de este equipo» as the page was told it, the note.
#   bash /k/n19.sh                    (N19_TIMEOUT: each boot cut at so many seconds, 5400)
set -uo pipefail
OUT=/out
V=$OUT/n19
IMG=/tmp/n19.img
LIMIT=${N19_TIMEOUT:-5400}
fail=0
bad() {
  echo "[n19] $*"
  fail=1
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}
for v in 1 2 3; do
  for f in disk.img kernel.elf BOOTX64.EFI; do
    [ -f "$V/v$v/$f" ] || { echo "[n19] no $V/v$v/$f: kernel/n19-host.sh builds the three versions"; exit 1; }
  done
done

# 0. The installed disk and the updates.
echo puerta-nuria | "$OUT/helix-install" --image "$IMG" --size $((3 << 30)) --system-image "$V/v1/disk.img" \
  --loader "$V/v1/BOOTX64.EFI" --kernel "$V/v1/kernel.elf" --release 1 --user nuria --full-name "Nuria Vega" \
  --uid 1001 --password-stdin | grep -v "^I1 \(system\|verify\) " || exit 1
for u in "2 v2" "3 v3" "1 v1"; do
  set -- $u
  "$OUT/helix-install" --make-update "/tmp/n19-u$1.img" --release "$1" --kernel "$V/$2/kernel.elf" \
    --system-image "$V/$2/disk.img" || exit 1
done
# Version 3 with a byte of its kernel changed after its SHA-256 was taken.
cp /tmp/n19-u3.img /tmp/n19-u3-changed.img
python3 -c "import sys; f = open(sys.argv[1], 'r+b'); f.seek(4096 + 100); b = f.read(1); f.seek(4096 + 100); f.write(bytes([b[0] ^ 1]))" \
  /tmp/n19-u3-changed.img
check() {
  "$OUT/helix-install" --check "$IMG" > /tmp/n19-check.txt 2>&1
  grep -a "^I1 check: [0-9]* sectors\|^I1 check: slot\|^I1 check: BAD" /tmp/n19-check.txt | sed "s/^/  [host] /"
}
# The SHA-256 of slot $1 (A or B), whole, as the host reads it: (first sector, sectors) from the check.
slot_sha() {
  local at
  if [ "$1" = A ]; then
    at=$(sed -n 's/^I1 check: [0-9]* sectors; ESP at [0-9]* ([0-9]* sectors), system at \([0-9]*\) (\([0-9]*\)).*/\1 \2/p' /tmp/n19-check.txt)
  else
    at=$(sed -n 's/^I1 check: slot B at \([0-9]*\) (\([0-9]*\))/\1 \2/p' /tmp/n19-check.txt)
  fi
  set -- $at
  dd if="$IMG" bs=512 skip="$1" count="$2" status=none | sha256sum | cut -d" " -f1
}
# Whether slot $1 begins with version $2's image.
slot_is() {
  local at bytes
  if [ "$1" = A ]; then
    at=$(sed -n 's/^I1 check: [0-9]* sectors; ESP at [0-9]* ([0-9]* sectors), system at \([0-9]*\) .*/\1/p' /tmp/n19-check.txt)
  else
    at=$(sed -n 's/^I1 check: slot B at \([0-9]*\) .*/\1/p' /tmp/n19-check.txt)
  fi
  bytes=$(stat -c %s "$V/$2/disk.img")
  [ "$(dd if="$IMG" bs=512 skip="$at" count=$((bytes / 512)) status=none | sha256sum)" = "$(sha256sum < "$V/$2/disk.img")" ]
}
# N21: the state's second format, each slot its tries, and well and rescued at the end:
# boot X good Y tries TA TB versions VA VB last L from F well WA WB rescued R.
state() { grep -a "^I1 check: slots " /tmp/n19-check.txt | sed "s/^I1 check: slots //"; }
# A file of nuria's home, from the data volume (n14-read.py: the data volume is /home), and her note.
home() { python3 /k/n14-read.py "$IMG" "/nuria/$1" 2> /dev/null; }
note() { python3 /k/n14-read.py "$IMG" --note /nuria 2> /dev/null; }
boot() {
  local name=$1 reboot=$2
  shift 2
  local serial=$OUT/n19-serial-$name.log disks=()
  local n=1
  for d in "$@"; do
    disks+=(-drive "if=none,id=u$n,format=raw,readonly=on,file=$d" -device "virtio-blk-pci,drive=u$n,disable-legacy=on,serial=helix-update-$n")
    n=$((n + 1))
  done
  rm -f "/tmp/qmp-n19.sock" "$serial"
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 $reboot $(FIRMWARE "n19-$name") \
    -drive "if=none,id=disk,format=raw,file=$IMG" -device virtio-blk-pci,drive=disk,disable-legacy=on \
    "${disks[@]}" \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial "file:$serial" -qmp unix:/tmp/qmp-n19.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n19.py "$name" /tmp/qmp-n19.sock "$serial" "$OUT/n19" "$LIMIT" || bad "boot $name: not every check passed"
  wait $qemu
  grep -a "helix-boot: slots\|HELIX-KERNEL: slots\|HELIX-KERNEL: N19\|HELIX-PERSON: proposal\|HELIX-IMMUNE: \(Linux\|the first\)\|PANIC" \
    "$serial" | sed "s/\r//; s/^/  /"
}

check
st=$(state)
echo "[n19] the installed disk: $st"
case "$st" in
  "boot A good A tries 3 0 versions 1 0 "*) ;;
  *) bad "N19.1: the installed disk is not slot A, version 1, the good one ($st)" ;;
esac
grep -q "^I1 check: good" /tmp/n19-check.txt || bad "N19.1: helix-install --check does not find the installed disk good"
a0=$(slot_sha A)

# 1. Version 1, and version 2 written into B.
boot first -no-reboot /tmp/n19-u2.img
check
st=$(state)
echo "[n19] after the update: $st"
[ "$(slot_sha A)" = "$a0" ] || bad "N19.2: slot A changed with the update"
slot_is B v2 || bad "N19.2: slot B does not have version 2's image"
case "$st" in
  "boot B good A tries "[23]" 3 versions 1 2 "*) ;;
  *) bad "N19.2: the state is not version 2 in B, with 3 tries ($st)" ;;
esac

# 2. Version 2 on trial; the refusals.
boot second -no-reboot /tmp/n19-u1.img /tmp/n19-u3-changed.img /tmp/n19-u3.img
check
st=$(state)
echo "[n19] after version 2 came up: $st"
case "$st" in
  "boot B good B tries "[0-3]" 3 versions 1 2 "*) ;;
  *) bad "N19.4: version 2 is not the good one ($st)" ;;
esac
[ "$(slot_sha A)" = "$a0" ] || bad "N19.6: slot A changed with an update that was refused"
b2=$(slot_sha B)
echo "  [host] her note: $(note)"
note | grep -q "antes-de-actualizar" || bad "N19.3: her note is not there on version 2"
for f in n19-update-2.txt n19-old.txt n19-changed.txt n19-rejected.txt; do
  echo "  [host] $f: $(home "$f" | tr '\n' '|')"
done
home n19-old.txt | grep -q "refused: version 1 is not newer than 2" || bad "N19.6: the older version was not refused as such"
home n19-changed.txt | grep -q "refused: the kernel does not match its SHA-256: nothing written" ||
  bad "N19.6: the changed kernel was not refused as such"
home n19-rejected.txt | grep -q "the person rejected it: nothing written" || bad "N19.6: the rejected update was not said so"
home n19-about-2.json | grep -q '"state": "good"' || bad "«Acerca de» does not say version 2 came up well"

# 3. Version 2 without counting; version 3 into A.
boot third -no-reboot /tmp/n19-u3.img
check
st=$(state)
echo "[n19] after the second update: $st"
[ "$(slot_sha B)" = "$b2" ] || bad "N19.2: slot B (the running one) changed with the update to version 3"
case "$st" in
  "boot A good B tries 3 3 versions 3 2 "*) ;;
  *) bad "the state is not version 3 in A, with 3 tries ($st)" ;;
esac

# 4. Version 3 tried, and back on version 2, the machine restarting itself.
boot back ""
check
st=$(state)
echo "[n19] after going back: $st"
case "$st" in
  "boot B good B tries 0 3 versions 3 2 last 1 from A well 0 2 rescued -") ;;
  *) bad "N19.5: the state is not back on version 2, having gone back from A ($st)" ;;
esac
home n19-about-5.json | grep -q '"state": "rolled-back"' || bad "N19.5: «Acerca de» does not say version 3 did not come up"
echo "  [host] «Acerca de»: $(home n19-about-5.json | sed -n 's/.*"text": "\([^"]*\)".*/\1/p' | head -1)"
note | grep -q "antes-de-actualizar" || bad "N19.5: her note is not there after going back"

[ "$fail" = 0 ] && echo "[n19] updating without fear: version 2 written, kept, and version 3 undone by itself"
[ "$fail" = 0 ]
