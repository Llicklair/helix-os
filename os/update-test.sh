#!/usr/bin/env bash
# Hitos J and K (docs/sistema.md): updates Hélix Live in a virtual machine with Secure Boot, from
# disks, and judges J1-J6 from the serial console and from what the disk keeps (update-judge.py
# reads it from outside the machine between the phases). It runs on the disk firstboot-test.sh
# left (version 1 in slot A, the first boot's assistant done, the person's things in Datos), with
# the test updates build.sh made (/work/update-*.img):
#   1. version 1 is updated to 2 (the helix.update credential), and boots 2 (J1, J2, J3)
#   2. version 2 boots again, with every check of boot-test.sh (J4; A, C, D, G, H, I on it)
#   3. updates that have to be refused: a piece changed, a version that is not newer (J6); one
#      not signed, one signed with another key, one with SHA256SUMS changed after it was
#      signed, and one whose UKI is not signed with db (K4)
#   4. version 3, with helix broken: it has to fail 3 times and go back to 2 by itself (J5)
# Inside the machine, helix-updatecheck.service writes each boot's facts into Datos and carries
# out the update the credential names.
#   update-test.sh <disk image> <out dir>
set -uo pipefail
DISK=$1
OUT=$2/update
HERE=$(dirname "$0")
JUDGE="python3 $HERE/update-judge.py"
mkdir -p "$OUT"
. "$HERE/firmware.sh"

# One machine, booted as many times as it restarts itself, until its console says `until`.
vm() { # name minutes until [extra QEMU arguments...]
  local name=$1 minutes=$2 until=$3
  shift 3
  local dir=$OUT/$name
  mkdir -p "$dir"
  local serial=$dir/serial.log vars=/tmp/ovmf-vars-$name.fd monitor=/tmp/qemu-monitor-$name
  : > "$serial"
  firmware "$vars"
  echo "[update] $(date +%T) $name: QEMU, Secure Boot, KVM: $([ "$ACCEL" = kvm ] && echo yes || echo no, software)"
  qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
    -drive file="$DISK",format=raw,if=virtio "$@" -nic none -display none -vga std \
    -serial file:"$serial" -monitor unix:"$monitor",server,nowait 2> "$dir/qemu.err" &
  local qemu=$! result=timeout
  for _ in $(seq $((minutes * 12))); do
    grep -aqE "$until" "$serial" && { result=done; break; }
    kill -0 $qemu 2> /dev/null || { result=qemu-exited; cat "$dir/qemu.err"; break; }
    sleep 5
  done
  python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(b"quit\n"); time.sleep(1)' \
    "$monitor" 2> /dev/null
  wait $qemu 2> /dev/null
  echo "[update] $(date +%T) $name: $result"
  # What the update, the health check and the facts said, once each (not systemd's echo).
  grep -a "HELIX-UPDATE\|HELIX-HEALTH\|helix-update:\|Linux version" "$serial" | grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | sed 's/\r//'
  echo "$result" > "$dir/result.txt"
}
drive() { echo "file=$1,format=raw,if=virtio,readonly=on"; }
credential() { echo "type=11,value=io.systemd.credential:helix.update=$1"; }
DONE="HELIX-UPDATECHECK: boot [0-9a-f]*: done on version"

$JUDGE measure "$DISK" "$OUT/disk-0-before.json"
echo "[update] 1: version 1 is updated to 2 from a disk, and boots it"
vm 1-to-2 40 "$DONE [0-9]" -drive "$(drive /work/update-2.img)" -smbios "$(credential /dev/vdb)"
$JUDGE measure "$DISK" "$OUT/disk-1-after-2.json"

echo "[update] 2: version 2 boots again, with every check of the other hitos"
bash "$HERE/boot-test.sh" "$DISK" "$OUT/2-again"
$JUDGE measure "$DISK" "$OUT/disk-2-again.json"

echo "[update] 3: updates that have to be refused: a piece changed, one not newer (J6), and four not signed right (K4)"
vm 3-refused 40 "$DONE [0-9]" -drive "$(drive /work/update-bad.img)" -drive "$(drive /work/update-old.img)" \
  -drive "$(drive /work/update-unsigned.img)" -drive "$(drive /work/update-other-key.img)" \
  -drive "$(drive /work/update-sums-changed.img)" -drive "$(drive /work/update-uki-not-db.img)" \
  -smbios "$(credential "/dev/vdb /dev/vdc /dev/vdd /dev/vde /dev/vdf /dev/vdg")"
$JUDGE measure "$DISK" "$OUT/disk-3-refused.json"

echo "[update] 4: version 3, with helix broken: it has to go back to 2 by itself"
vm 4-to-3-back 100 "$DONE 2" -drive "$(drive /work/update-3.img)" -smbios "$(credential /dev/vdb)"
$JUDGE measure "$DISK" "$OUT/disk-4-back.json"

$JUDGE facts "$DISK" "$OUT/facts.jsonl"
$JUDGE judge "$OUT"
