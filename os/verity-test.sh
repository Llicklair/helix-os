#!/usr/bin/env bash
# Hito L (docs/sistema.md): bytes of a slot changed from outside the machine, then booted, with
# Secure Boot. On copies of the disk firstboot-test.sh left (version 1 in slot A, which came up
# well, so its entry has no tries left to count):
#   L2 data  one byte of slot A changed inside the program helix (the first block of /usr/bin/helix)
#   L2 tree  one byte of slot A's hash tree changed (its first block, the top of the tree)
#   L3       version 2 written into B by helix-update, and the machine powered off before B's first
#            boot (the helix.update-then credential); then one byte of B changed inside helix. It
#            has to try B 3 times and go back to version 1 in A by itself.
# L2's machines do not restart (-no-reboot): each one ends at its first restart. L3's restarts
# until version 1 says it is done. Then update-judge.py verity judges L1-L5 from what every test
# left.
#   verity-test.sh <out dir>
set -uo pipefail
OUT=$1
DIR=$OUT/verity
HERE=$(dirname "$0")
JUDGE="python3 $HERE/update-judge.py"
. "$HERE/firmware.sh"
mkdir -p "$DIR"
DISK=/work/l.img

# One machine, until its console says `until` or QEMU ends (a restart with -no-reboot, a power off).
vm() { # name minutes until [extra QEMU arguments...]
  local name=$1 minutes=$2 until=$3
  shift 3
  local dir=$DIR/$name
  mkdir -p "$dir"
  local serial=$dir/serial.log vars=/tmp/ovmf-vars-l-$name.fd monitor=/tmp/qemu-monitor-l-$name
  : > "$serial"
  firmware "$vars"
  echo "[verity] $(date +%T) $name: QEMU, Secure Boot, KVM: $([ "$ACCEL" = kvm ] && echo yes || echo no, software)"
  qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
    -drive file="$DISK",format=raw,if=virtio "$@" -nic none -display none -vga std \
    -serial file:"$serial" -monitor unix:"$monitor",server,nowait 2> "$dir/qemu.err" &
  local qemu=$! result=timeout
  for _ in $(seq $((minutes * 12))); do
    grep -aqE "$until" "$serial" && { result=done; break; }
    kill -0 $qemu 2> /dev/null || { result=qemu-exited; break; }
    sleep 5
  done
  python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(b"quit\n"); time.sleep(1)' \
    "$monitor" 2> /dev/null
  wait $qemu 2> /dev/null
  echo "[verity] $(date +%T) $name: $result"
  sed 's/\r//' "$serial" | grep -a "device-mapper: verity\|reboot: \|HELIX-ROOT\|HELIX-UPDATE\|HELIX-HEALTH\|Linux version\|^helix: " |
    grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | cut -c1-220
  echo "$result" > "$dir/result.txt"
}
credential() { echo "type=11,value=io.systemd.credential:$1"; }

echo "[verity] L2 data: one byte of slot A changed inside helix"
cp --sparse=always /work/after-firstboot.img "$DISK"
$JUDGE change-byte "$DISK" helix-a helix "$DIR/l2-data.json"
vm l2-data 20 "^NOTHING$" -no-reboot

echo "[verity] L2 tree: one byte of slot A's hash tree changed"
cp --sparse=always /work/after-firstboot.img "$DISK"
$JUDGE change-byte "$DISK" helix-a tree "$DIR/l2-tree.json"
vm l2-tree 20 "^NOTHING$" -no-reboot

echo "[verity] L3: version 2 written into B, then one byte of B changed before its first boot"
cp --sparse=always /work/after-firstboot.img "$DISK"
vm l3-update 45 "^NOTHING$" -drive "file=/work/update-2.img,format=raw,if=virtio,readonly=on" \
  -smbios "$(credential helix.update=/dev/vdb)" -smbios "$(credential helix.update-then=poweroff)"
$JUDGE measure "$DISK" "$DIR/l3-disk-written.json"
$JUDGE change-byte "$DISK" helix-b helix "$DIR/l3-changed.json"
vm l3-back 90 "HELIX-UPDATECHECK: boot [0-9a-f]*: done on version 1"
$JUDGE measure "$DISK" "$DIR/l3-disk-back.json"
$JUDGE facts "$DISK" "$DIR/l3-facts.jsonl"
rm -f "$DISK"

$JUDGE verity "$OUT"
