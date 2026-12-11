#!/usr/bin/env bash
# docs/nucleo.md, N20: verified boot with the person's keys, on Hélix's own kernel. Runs inside the
# builder container, with kernel/out at /out, the kernel folder at /k and the keys' folder at /keys
# (read-only), after kernel/n20-host.sh built versions 1 and 2 with those keys into out/n20/v1 and v2
# (each its sealed disk with the public keys, its signed kernel with that seal, its signed loader).
#
# 0. The installed disk (version 1 in slot A, nuria its person) and five update disks: version 2
#    unsigned, signed with another key, its header changed after signing, its kernel signed by
#    another db key, and version 2 well signed.
# 1. N20.2, the firmware: with only the person's keys, it starts the signed loader and neither an
#    unsigned one nor one signed with another key.
# 2. N20.1 and N20.4 (n20.py first): Secure Boot on and who signed; the four refused, the fifth
#    written into B. The host: A untouched, B version 2, what each refusal said.
# 3. N20.5 and N20.3 (n20.py second): version 2 on trial with Secure Boot, comes up well; a byte
#    changed in /usr/bin/sort of slot B is found when read.
# 4. N20.2, the loader (n20.py refused): slot B's kernel with a byte changed, signed by another db
#    key, and unsigned, each from the disk as step 3 left it: version 1 in A starts instead.
# 5. N20.6: no private key's bytes in the disk, the updates, the versions' files.
#   bash /k/n20.sh                    (N20_TIMEOUT: each boot cut at so many seconds, 5400)
set -uo pipefail
OUT=/out
V=$OUT/n20
K=/keys
IMG=/tmp/n20.img
LIMIT=${N20_TIMEOUT:-5400}
fail=0
bad() {
  echo "[n20] $*"
  fail=1
}
# The machine: OVMF with Secure Boot on (it needs SMM) and only the keys of /keys (os/keys.sh made
# ovmf-vars.fd), the code read-only and a fresh copy of the variables for each boot.
machine() {
  cp "$K/ovmf-vars.fd" "/tmp/vars-$1.fd"
  echo -machine q35,smm=on -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
    -drive "if=pflash,format=raw,unit=1,file=/tmp/vars-$1.fd"
}
for v in 1 2; do
  for f in disk.img kernel.elf BOOTX64.EFI helix-install; do
    [ -f "$V/v$v/$f" ] || { echo "[n20] no $V/v$v/$f: kernel/n20-host.sh builds the two versions"; exit 1; }
  done
done
for f in ovmf-vars.fd db.crt update.key update.pem other-db.key other-db.crt other-update.key other-update.pem; do
  [ -s "$K/$f" ] || { echo "[n20] no $K/$f: os/keys.sh makes it"; exit 1; }
done
# The common name the kernel says signed it (helix-sign reads it from db's certificate).
SIGNER=$(openssl x509 -in "$K/db.crt" -noout -subject -nameopt RFC2253 | sed 's/^subject=//; s/^CN=//; s/,.*//')
echo "[n20] db: $SIGNER"

# 0. The installed disk, and the updates.
# Version 1's helix-install: it copies itself to the boot partition, the rescue's program.
echo puerta-nuria | "$V/v1/helix-install" --image "$IMG" --size $((3 << 30)) --system-image "$V/v1/disk.img" \
  --loader "$V/v1/BOOTX64.EFI" --kernel "$V/v1/kernel.elf" --release 1 --user nuria --full-name "Nuria Vega" \
  --uid 1001 --password-stdin | grep -v "^I1 \(system\|verify\) " || exit 1
U=/tmp/n20-u
make_update() { # file kernel [signing key, its public half]
  local file=$1 kernel=$2
  shift 2
  "$V/v1/helix-install" --make-update "$file" --release 2 --kernel "$kernel" --system-image "$V/v2/disk.img" \
    ${1:+--sign "$1" --update-key "$2"} || exit 1
}
# Version 2's kernel without its signature (helix-sign's footer: the ELF's length is its last 4 bytes),
# and signed with someone else's db key instead.
python3 - "$V/v2/kernel.elf" /tmp/v2-elf <<'PY' || exit 1
import struct, sys
b = open(sys.argv[1], "rb").read()
assert b[-16:-8] == b"HXSIGNED", "version 2's kernel is not signed"
open(sys.argv[2], "wb").write(b[:struct.unpack("<I", b[-4:])[0]])
PY
"$V/v1/helix-install" --sign-kernel /tmp/v2-elf --key "$K/other-db.key" --cert "$K/other-db.crt" --out /tmp/v2-other.elf || exit 1
make_update "${U}1.img" "$V/v2/kernel.elf"
make_update "${U}2.img" "$V/v2/kernel.elf" "$K/other-update.key" "$K/other-update.pem"
make_update "${U}3.img" "$V/v2/kernel.elf" "$K/update.key" "$K/update.pem"
# Its header changed after it was signed: version 4 where it said 2.
python3 - "${U}3.img" <<'PY' || exit 1
import sys
f = open(sys.argv[1], "r+b")
head = f.read(4096)
assert head.count(b"\nrelease 2\n") == 1
f.seek(0)
f.write(head.replace(b"\nrelease 2\n", b"\nrelease 4\n"))
PY
make_update "${U}4.img" /tmp/v2-other.elf "$K/update.key" "$K/update.pem"
make_update "${U}5.img" "$V/v2/kernel.elf" "$K/update.key" "$K/update.pem"

check() {
  "$V/v1/helix-install" --check "$IMG" > /tmp/n20-check.txt 2>&1
  grep -a "^I1 check: [0-9]* sectors\|^I1 check: slot\|^I1 check: BAD" /tmp/n20-check.txt | sed "s/^/  [host] /"
}
at_of() { # the first sector and the sectors of slot A or B, as the check says them
  if [ "$1" = A ]; then
    sed -n 's/^I1 check: [0-9]* sectors; ESP at [0-9]* ([0-9]* sectors), system at \([0-9]*\) (\([0-9]*\)).*/\1 \2/p' /tmp/n20-check.txt
  else
    sed -n 's/^I1 check: slot B at \([0-9]*\) (\([0-9]*\))/\1 \2/p' /tmp/n20-check.txt
  fi
}
slot_sha() {
  set -- $(at_of "$1")
  dd if="$IMG" bs=512 skip="$1" count="$2" status=none | sha256sum | cut -d" " -f1
}
slot_is() { # whether slot $1 begins with version $2's image
  local at bytes
  set -- $(at_of "$1") "$2"
  bytes=$(stat -c %s "$V/$3/disk.img")
  [ "$(dd if="$IMG" bs=512 skip="$1" count=$((bytes / 512)) status=none | sha256sum)" = "$(sha256sum < "$V/$3/disk.img")" ]
}
state() { grep -a "^I1 check: slots " /tmp/n20-check.txt | sed "s/^I1 check: slots //"; }
home() { python3 /k/n14-read.py "$IMG" "/nuria/$1" 2> /dev/null; }
note() { python3 /k/n14-read.py "$IMG" --note /nuria 2> /dev/null; }
# A boot of $IMG with update disks: name, then the disks.
boot() {
  local name=$1 what=$2
  shift 2
  local serial=$OUT/n20-serial-$name.log disks=() n=1
  for d in "$@"; do
    disks+=(-drive "if=none,id=u$n,format=raw,readonly=on,file=$d" -device "virtio-blk-pci,drive=u$n,disable-legacy=on,serial=helix-update-$n")
    n=$((n + 1))
  done
  rm -f /tmp/qmp-n20.sock "$serial"
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 $(machine "$name") -cpu max -m 2048 -no-reboot \
    -drive "if=none,id=disk,format=raw,file=$IMG" -device virtio-blk-pci,drive=disk,disable-legacy=on \
    "${disks[@]}" \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial "file:$serial" -qmp unix:/tmp/qmp-n20.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n20.py "$what" /tmp/qmp-n20.sock "$serial" "$V" "$SIGNER" "$LIMIT" || bad "boot $name: not every check passed"
  wait $qemu
  grep -a "helix-boot: \(slots\|secure\)\|HELIX-KERNEL: \(slots\|secure\|seal\)\|HELIX-PERSON: proposal\|PANIC" \
    "$serial" | sed "s/\r//; s/^/  /"
}

# 1. The firmware: a boot partition with only the loader, as a folder (QEMU's vvfat).
firmware_boot() { # name loader: whether the loader ran, by the serial port
  local dir=/tmp/n20-esp-$1 serial=$OUT/n20-serial-firmware-$1.log
  rm -rf "$dir" "$serial"
  mkdir -p "$dir/EFI/BOOT"
  cp "$2" "$dir/EFI/BOOT/BOOTX64.EFI"
  # shellcheck disable=SC2046
  qemu-system-x86_64 $(machine "fw-$1") -cpu max -m 1024 -no-reboot \
    -drive "if=none,id=esp,format=raw,readonly=on,file=fat:$dir" -device virtio-blk-pci,drive=esp,disable-legacy=on \
    -display none -vga std -serial "file:$serial" &
  local qemu=$! waited=0
  while [ $waited -lt 300 ]; do
    sed 's/\r/\n/g' "$serial" 2> /dev/null | grep -aq "helix-boot\|Access Denied\|Security Violation\|No bootable\|Shell>" && break
    sleep 5
    waited=$((waited + 5))
  done
  sleep 5
  kill $qemu 2> /dev/null
  wait $qemu 2> /dev/null
  echo "  [firmware $1] $(sed 's/\r/\n/g' "$serial" | grep -a "helix-boot\|Access Denied\|Security Violation\|No bootable" | head -2 | tr '\n' '|')"
  grep -aq "helix-boot" "$serial"
}
cp "$V/v1/BOOTX64.EFI" /tmp/n20-unsigned.efi
sbattach --remove /tmp/n20-unsigned.efi > /dev/null || exit 1
sbsign --key "$K/other-db.key" --cert "$K/other-db.crt" --output /tmp/n20-other.efi /tmp/n20-unsigned.efi 2> /dev/null || exit 1
firmware_boot signed "$V/v1/BOOTX64.EFI" || bad "N20.1: the firmware does not start the loader the person's db key signed"
firmware_boot unsigned /tmp/n20-unsigned.efi && bad "N20.2: the firmware starts an unsigned loader"
firmware_boot other /tmp/n20-other.efi && bad "N20.2: the firmware starts a loader signed with another key"

check
st=$(state)
echo "[n20] the installed disk: $st"
case "$st" in
  "boot A good A tries 3 0 versions 1 0 "*) ;;
  *) bad "the installed disk is not slot A, version 1, the good one ($st)" ;;
esac
a0=$(slot_sha A)

# 2. Version 1: the four refusals, and version 2 written into B.
boot first first "${U}1.img" "${U}2.img" "${U}3.img" "${U}4.img" "${U}5.img"
check
st=$(state)
echo "[n20] after the updates: $st"
[ "$(slot_sha A)" = "$a0" ] || bad "N20.5: slot A changed with the updates"
slot_is B v2 || bad "N20.4: slot B does not have version 2's image"
case "$st" in
  "boot B good A tries "[23]" 3 versions 1 2 "*) ;;
  *) bad "N20.4: the state is not version 2 in B, with 3 tries ($st)" ;;
esac
for f in n20-unsigned.txt n20-other.txt n20-header.txt n20-kernel.txt n20-update-2.txt; do
  echo "  [host] $f: $(home "$f" | tr '\n' '|')"
done
home n20-unsigned.txt | grep -q "refused: the update is not signed: nothing written" || bad "N20.4: the unsigned update was not refused as such"
home n20-other.txt | grep -q "refused: the update's signature is not of this system's update key: nothing written" ||
  bad "N20.4: the update signed with another key was not refused as such"
home n20-header.txt | grep -q "refused: the update's signature is not of this system's update key: nothing written" ||
  bad "N20.4: the update whose header changed after signing was not refused as such"
home n20-kernel.txt | grep -q "refused: its kernel is not signed with the key of db's certificate" ||
  bad "N20.4: the update whose kernel db did not sign was not refused as such"

# 3. Version 2 on trial, with a byte changed in /usr/bin/sort of slot B (N20.3).
python3 /k/helixfs.py "$V/v2/disk.img" --tamper /tmp/v2-sort.img --path /usr/bin/sort || exit 1
set -- $(at_of B)
cmp -l "$V/v2/disk.img" /tmp/v2-sort.img | while read -r at _ new; do
  printf "\\$new" | dd of="$IMG" bs=1 seek=$(($1 * 512 + at - 1)) conv=notrunc status=none
done
rm -f /tmp/v2-sort.img
boot second second
check
st=$(state)
echo "[n20] after version 2 came up: $st"
case "$st" in
  "boot B good B tries "[0-3]" 3 versions 1 2 "*) ;;
  *) bad "N20.5: version 2 is not the good one ($st)" ;;
esac
[ "$(slot_sha A)" = "$a0" ] || bad "N20.5: slot A changed"
echo "  [host] n20-sort.txt: $(home n20-sort.txt | tr '\n' '|')"
home n20-sort.txt | grep -q "exit 1" || bad "N20.3: reading the changed /usr/bin/sort did not fail"
home n20-about-2.json | grep -q '"state": "good"' || bad "«Acerca de» does not say version 2 came up well"
note | grep -q "antes-de-n20" || bad "N20.5: her note is not there on version 2"
cp --sparse=always "$IMG" /tmp/n20-good.img

# 4. The loader: slot B's kernel changed three ways, each from the disk as step 3 left it.
cp "$V/v2/kernel.elf" /tmp/v2-byte.elf
python3 -c "import sys; f = open(sys.argv[1], 'r+b'); f.seek(4096 + 100); b = f.read(1); f.seek(4096 + 100); f.write(bytes([b[0] ^ 1]))" \
  /tmp/v2-byte.elf
for way in "byte /tmp/v2-byte.elf refused-about" "other /tmp/v2-other.elf refused" "unsigned /tmp/v2-elf refused"; do
  set -- $way
  cp --sparse=always /tmp/n20-good.img "$IMG"
  python3 /k/n20-slot.py "$IMG" --kernel B "$2" | sed "s/^/  [host] /" || exit 1
  boot "refused-$1" "$3"
  check
  st=$(state)
  echo "[n20] after slot B's kernel ($1) was refused: $st"
  case "$st" in
    # A good once version 1 came up well, which only the boot nuria enters waits for.
    "boot A good "[AB]" tries "[0-3]" 0 versions 1 2 last 2 from B "*) ;;
    *) bad "N20.2: the state does not say slot B's kernel ($1) was refused ($st)" ;;
  esac
done
home n20-about-refused.json | grep -q '"state": "refused"' || bad "N20.2: «Acerca de» does not say slot B's kernel was refused"
echo "  [host] «Acerca de»: $(home n20-about-refused.json | sed -n 's/.*"text": "\([^"]*\)".*/\1/p' | head -1)"

# 5. N20.6: what goes out with a disk or an update.
python3 /k/n20-keys.py "$K" /tmp/n20-good.img "${U}1.img" "${U}5.img" /tmp/v2-other.elf \
  "$V"/v1/disk.img "$V"/v1/kernel.elf "$V"/v1/BOOTX64.EFI "$V"/v2/disk.img "$V"/v2/kernel.elf "$V"/v2/BOOTX64.EFI ||
  bad "N20.6: a private key's bytes went out"

[ "$fail" = 0 ] && echo "[n20] verified boot: only the person's keys start the loader and the kernels, and sign the updates"
[ "$fail" = 0 ]
