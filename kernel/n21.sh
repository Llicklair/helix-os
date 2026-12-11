#!/usr/bin/env bash
# docs/nucleo.md, N21: every boot counts, and the rescue. Runs inside the builder container, with
# kernel/out at /out, the kernel folder at /k and the test keys at /keys (read-only), after
# kernel/n20-host.sh built versions 1 and 2 with those keys into out/n20/v1 and v2. Secure Boot on.
#
# 0. The installed disk (version 1 in slot A, nuria its person), and version 2 written into slot B on
#    the host (helix-install --apply-update, as the kernel would). Two update disks: version 2
#    unsigned, and version 2 signed with the person's update key.
# 1. Version 2 comes up well (n21.py up): the host reads its tries back, 3 (N21.1).
# 2. N21.1 (n21.py back): a byte changed in /usr/bin/helix-display of slot B: three tries, back to A.
# 3. N21.2 (n20.py refused): from step 1's disk, a byte changed in slot B's kernel: the loader refuses
#    it and starts version 1 in A.
# 4. N21.3 and N21.4 (n21.py rescue): from step 2's disk, the same file changed in slot A: after A's
#    tries the rescue, which writes version 2 from the signed disk into A, and restarts into it.
#   bash /k/n21.sh             (N21_TIMEOUT: each boot cut at so many seconds, 5400; the rescue's, 3 times)
set -uo pipefail
OUT=/out
V=$OUT/n20
K=/keys
IMG=/tmp/n21.img
LIMIT=${N21_TIMEOUT:-5400}
CHANGED=/usr/bin/helix-display
fail=0
bad() {
  echo "[n21] $*"
  fail=1
}
machine() {
  cp "$K/ovmf-vars.fd" "/tmp/vars-$1.fd"
  echo -machine q35,smm=on -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
    -drive "if=pflash,format=raw,unit=1,file=/tmp/vars-$1.fd"
}
for v in 1 2; do
  for f in disk.img kernel.elf BOOTX64.EFI helix-install; do
    [ -f "$V/v$v/$f" ] || { echo "[n21] no $V/v$v/$f: N20_BUILD_ONLY=1 bash kernel/n20-host.sh builds them"; exit 1; }
  done
done
SIGNER=$(openssl x509 -in "$K/db.crt" -noout -subject -nameopt RFC2253 | sed 's/^subject=//; s/^CN=//; s/,.*//')

# 0. The installed disk, version 2 in B, and the update disks.
# Version 1's helix-install: it copies itself to the boot partition, the rescue's program.
echo puerta-nuria | "$V/v1/helix-install" --image "$IMG" --size $((3 << 30)) --system-image "$V/v1/disk.img" \
  --loader "$V/v1/BOOTX64.EFI" --kernel "$V/v1/kernel.elf" --release 1 --user nuria --full-name "Nuria Vega" \
  --uid 1001 --password-stdin | grep -v "^I1 \(system\|verify\) " || exit 1
"$V/v1/helix-install" --make-update /tmp/n21-unsigned.img --release 2 --kernel "$V/v2/kernel.elf" \
  --system-image "$V/v2/disk.img" || exit 1
"$V/v1/helix-install" --make-update /tmp/n21-signed.img --release 2 --kernel "$V/v2/kernel.elf" \
  --system-image "$V/v2/disk.img" --sign "$K/update.key" --update-key "$K/update.pem" || exit 1
"$V/v1/helix-install" --apply-update "$IMG" /tmp/n21-signed.img --update-key "$K/update.pem" --db-cert "$K/db.crt" |
  tail -1 | sed "s/^/  [host] /"

check() {
  "$V/v1/helix-install" --check "$IMG" > /tmp/n21-check.txt 2>&1
  grep -a "^I1 check: slots\|^I1 check: BAD" /tmp/n21-check.txt | sed "s/^/  [host] /"
}
at_of() {
  if [ "$1" = A ]; then
    sed -n 's/^I1 check: [0-9]* sectors; ESP at [0-9]* ([0-9]* sectors), system at \([0-9]*\) (\([0-9]*\)).*/\1 \2/p' /tmp/n21-check.txt
  else
    sed -n 's/^I1 check: slot B at \([0-9]*\) (\([0-9]*\))/\1 \2/p' /tmp/n21-check.txt
  fi
}
state() { grep -a "^I1 check: slots " /tmp/n21-check.txt | sed "s/^I1 check: slots //"; }
note() { python3 /k/n14-read.py "$IMG" --note /nuria 2> /dev/null; }
# A byte changed in the middle of $CHANGED of slot $1, whose image is version $2's.
change_file() {
  python3 /k/helixfs.py "$V/$2/disk.img" --tamper /tmp/n21-t.img --path "$CHANGED" > /dev/null || exit 1
  set -- $(at_of "$1")
  cmp -l "$V/$2/disk.img" /tmp/n21-t.img | while read -r at _ new; do
    printf "\\$new" | dd of="$IMG" bs=1 seek=$(($1 * 512 + at - 1)) conv=notrunc status=none
  done
  rm -f /tmp/n21-t.img
}
# A boot: its name, the program and mode that plays the person, whether the machine may restart
# itself, its limit, then the update disks.
boot() {
  local name=$1 program=$2 mode=$3 reboot=$4 limit=$5
  shift 5
  local serial=$OUT/n21-serial-$name.log disks=() n=1
  for d in "$@"; do
    disks+=(-drive "if=none,id=u$n,format=raw,readonly=on,file=$d" -device "virtio-blk-pci,drive=u$n,disable-legacy=on,serial=helix-update-$n")
    n=$((n + 1))
  done
  rm -f /tmp/qmp-n21.sock "$serial"
  # shellcheck disable=SC2046
  timeout "$limit" qemu-system-x86_64 $(machine "$name") -cpu max -m 2048 $reboot \
    -drive "if=none,id=disk,format=raw,file=$IMG" -device virtio-blk-pci,drive=disk,disable-legacy=on \
    "${disks[@]}" \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial "file:$serial" -qmp unix:/tmp/qmp-n21.sock,server=on,wait=off &
  qemu=$!
  if [ "$program" = n20 ]; then
    python3 /k/n20.py "$mode" /tmp/qmp-n21.sock "$serial" "$OUT/n21" "$SIGNER" "$limit"
  else
    python3 /k/n21.py "$mode" /tmp/qmp-n21.sock "$serial" "$OUT/n21" "$limit"
  fi || bad "boot $name: not every check passed"
  wait $qemu
  grep -a "helix-boot: \(slots\|secure\)\|HELIX-KERNEL: \(slots\|seal\)\|HELIX-RESCUE\|HELIX-PERSON: proposal\|PANIC" \
    "$serial" | sed "s/\r//; s/^/  /"
}
mkdir -p "$OUT/n21"

check
st=$(state)
echo "[n21] the installed disk, version 2 written into B: $st"
case "$st" in
  "boot B good A tries 3 3 versions 1 2 last 0 from - well 1 0 rescued -") ;;
  *) bad "the disk is not version 1 good in A and version 2 to try in B ($st)" ;;
esac

# 1. Version 2 comes up well, and has its tries back.
boot up n21 up -no-reboot "$LIMIT"
check
st=$(state)
echo "[n21] after version 2 came up: $st"
case "$st" in
  "boot B good B tries 3 3 versions 1 2 last 0 from - well 1 2 rescued -") ;;
  *) bad "N21.1: version 2 came up well, but its tries are not 3 again ($st)" ;;
esac
note | grep -q "antes-del-rescate" || bad "her note is not there"
cp --sparse=always "$IMG" /tmp/n21-good.img

# 2. N21.1: slot B no longer comes up well.
change_file B v2
boot back n21 back "" $((LIMIT * 2))
check
st=$(state)
echo "[n21] after version 2 stopped coming up: $st"
case "$st" in
  "boot A good A tries 3 0 versions 1 2 last 1 from B well 1 2 rescued -") ;;
  *) bad "N21.1: the state is not back on version 1, slot B having used up its tries ($st)" ;;
esac
cp --sparse=always "$IMG" /tmp/n21-b-broken.img

# 3. N21.2: from step 1's disk, slot B's kernel with a byte changed.
cp --sparse=always /tmp/n21-good.img "$IMG"
check > /dev/null
cp "$V/v2/kernel.elf" /tmp/n21-byte.elf
python3 -c "import sys; f = open(sys.argv[1], 'r+b'); f.seek(4096 + 100); b = f.read(1); f.seek(4096 + 100); f.write(bytes([b[0] ^ 1]))" \
  /tmp/n21-byte.elf
python3 /k/n20-slot.py "$IMG" --kernel B /tmp/n21-byte.elf | sed "s/^/  [host] /" || exit 1
boot refused n20 refused -no-reboot "$LIMIT"
check
st=$(state)
echo "[n21] after slot B's kernel was refused: $st"
case "$st" in
  "boot A good B tries "[0-3]" 0 versions 1 2 last 2 from B "*) ;;
  *) bad "N21.2: the state does not say slot B's kernel was refused ($st)" ;;
esac

# 4. N21.3 and N21.4: from step 2's disk, slot A no longer comes up well either.
cp --sparse=always /tmp/n21-b-broken.img "$IMG"
check > /dev/null
change_file A v1
boot rescue n21 rescue "" $((LIMIT * 3)) /tmp/n21-unsigned.img /tmp/n21-signed.img
check
st=$(state)
echo "[n21] after the rescue: $st"
case "$st" in
  "boot A good A tries 3 0 versions 2 2 "*) ;;
  *) bad "N21.4: the state is not version 2 written into A by the rescue, come up well ($st)" ;;
esac
note | grep -q "antes-del-rescate" || bad "N21.4: her note is not there after the rescue"

[ "$fail" = 0 ] && echo "[n21] every boot counts, and with both slots broken the rescue writes a good one"
[ "$fail" = 0 ]
