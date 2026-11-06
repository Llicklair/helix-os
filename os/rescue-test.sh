#!/usr/bin/env bash
# Hito M (docs/sistema.md): a broken slot no longer leaves the machine stuck. With Secure Boot, on
# copies of the disk firstboot-test.sh left (version 1 in slot A):
#   m-update  version 1 writes version 2 into B (helix-update, the helix.update credential) and
#             powers off (helix.update-then=poweroff)
#   m-good    version 2 boots from B and comes up well: its entry gets its 3 tries back. The disk
#             is kept as it is now (/work/m-good.img), and each case below starts from a copy:
#   M1        one byte of B changed inside helix: 3 tries stopped by dm-verity, then version 1 in A
#   M2        one byte of B's UKI changed: the firmware refuses it 3 times, systemd-boot restarts
#             each time (reboot-on-error), then version 1 in A
#   M3, M4    one byte changed inside helix in B and in A: after their tries the rescue entry
#             boots by itself, with two update disks: one without a signature (vdb) and version 2
#             (vdc). It has to wait 3 minutes without restarting; then the test types `e` and
#             Enter, and the rescue writes version 2, which has to boot.
# Then update-judge.py rescue judges M1-M5 from what every test left.
#   rescue-test.sh <out dir>
set -uo pipefail
OUT=$1
DIR=$OUT/rescue
HERE=$(dirname "$0")
JUDGE="python3 $HERE/update-judge.py"
. "$HERE/firmware.sh"
mkdir -p "$DIR"
DISK=/work/m.img
GOOD=/work/m-good.img
DONE="HELIX-UPDATECHECK: boot [0-9a-f]*: done on version"

# One machine, booted as many times as it restarts itself, until its console says `until` (or QEMU
# ends: a power off). With a monitor, for the keys and the picture of M3.
start() { # name [extra QEMU arguments...]
  NAME=$1
  shift
  mkdir -p "$DIR/$NAME"
  SERIAL=$DIR/$NAME/serial.log
  MONITOR=/tmp/qemu-monitor-m-$NAME
  : > "$SERIAL"
  firmware "/tmp/ovmf-vars-m-$NAME.fd"
  echo "[rescue] $(date +%T) $NAME: QEMU, Secure Boot, KVM: $([ "$ACCEL" = kvm ] && echo yes || echo no, software)"
  qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
    -drive file="$DISK",format=raw,if=virtio "$@" -nic none -display none -vga std \
    -serial file:"$SERIAL" -monitor unix:"$MONITOR",server,nowait 2> "$DIR/$NAME/qemu.err" &
  QEMU=$!
}
monitor() {
  python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); time.sleep(0.3); s.sendall((sys.argv[2] + "\n").encode()); time.sleep(1.5)' \
    "$MONITOR" "$1" 2> /dev/null
}
wait_for() { # pattern minutes: 0 when the console says it, 1 when QEMU ended, 2 at the time limit
  for _ in $(seq $(($2 * 12))); do
    grep -aqE "$1" "$SERIAL" && return 0
    kill -0 "$QEMU" 2> /dev/null || return 1
    sleep 5
  done
  return 2
}
stop() { # result
  monitor quit
  wait "$QEMU" 2> /dev/null
  echo "[rescue] $(date +%T) $NAME: $1"
  sed 's/\r//' "$SERIAL" | grep -a "device-mapper: verity\|HELIX-ROOT\|HELIX-UPDATE\|HELIX-HEALTH\|HELIX-BOOT-GOOD\|HELIX-RESCUE:\|Linux version\|Failed to start boot entry\|Error loading" |
    grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | cut -c1-240
  echo "$1" > "$DIR/$NAME/result.txt"
}
vm() { # name minutes until [extra QEMU arguments...]
  local name=$1 minutes=$2 until=$3 result
  shift 3
  start "$name" "$@"
  wait_for "$until" "$minutes"
  case $? in 0) result=done ;; 1) result=qemu-exited ;; *) result=timeout ;; esac
  stop "$result"
}
# A picture of what the screen shows now (QEMU's PPM, as PNG).
picture() { # out.png
  monitor "screendump /tmp/m-screen.ppm"
  python3 - /tmp/m-screen.ppm "$1" << 'EOF'
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
parts = data.split(maxsplit=4)
w, h = int(parts[1]), int(parts[2])
pixels = parts[4][: w * h * 3]
rows = b"".join(b"\x00" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))
chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
open(sys.argv[2], "wb").write(png)
print(f"[rescue] picture: {sys.argv[2]} ({w}x{h})")
EOF
}
credential() { echo "type=11,value=io.systemd.credential:$1"; }
drive() { echo "file=$1,format=raw,if=virtio,readonly=on"; }

echo "[rescue] version 2 written into B, then booted until it comes up well"
cp --sparse=always /work/after-firstboot.img "$DISK"
vm m-update 45 "^NOTHING$" -drive "$(drive /work/update-2.img)" \
  -smbios "$(credential helix.update=/dev/vdb)" -smbios "$(credential helix.update-then=poweroff)"
# The password the update set stays (helix.keep-password): M4 checks it still opens the desktop
# after the rescue (the fifth pass found it taken away here, before M3).
vm m-good 40 "$DONE 2" -smbios "$(credential helix.keep-password=1)"
$JUDGE measure "$DISK" "$DIR/m-good-disk.json"
cp --sparse=always "$DISK" "$GOOD"

echo "[rescue] M1: one byte of B changed inside helix (B came up well before)"
cp --sparse=always "$GOOD" "$DISK"
$JUDGE change-byte "$DISK" helix-b helix "$DIR/m1-changed.json"
vm m1 90 "$DONE 1"
$JUDGE measure "$DISK" "$DIR/m1-disk.json"
$JUDGE facts "$DISK" "$DIR/m1-facts.jsonl"

echo "[rescue] M2: one byte of B's UKI changed"
cp --sparse=always "$GOOD" "$DISK"
$JUDGE change-byte "$DISK" helix-b uki "$DIR/m2-changed.json"
vm m2 60 "$DONE 1"
$JUDGE measure "$DISK" "$DIR/m2-disk.json"
$JUDGE facts "$DISK" "$DIR/m2-facts.jsonl"

echo "[rescue] M3, M4: one byte changed inside helix in B and in A; two update disks"
cp --sparse=always "$GOOD" "$DISK"
$JUDGE change-byte "$DISK" helix-b helix "$DIR/m3-changed-b.json"
$JUDGE change-byte "$DISK" helix-a helix "$DIR/m3-changed-a.json"
start m3 -drive "$(drive /work/update-unsigned.img)" -drive "$(drive /work/update-2.img)"
result=timeout
if wait_for "HELIX-RESCUE: waiting for the person" 120; then
  kernels=$(grep -ac "Linux version" "$SERIAL")
  datos_before=$($JUDGE partition-sha "$DISK" helix-data)
  echo "[rescue] $(date +%T) m3: the rescue waits; 3 minutes without a key"
  sleep 180
  alive=no
  kill -0 "$QEMU" 2> /dev/null && alive=yes
  kernels_after=$(grep -ac "Linux version" "$SERIAL")
  waits=$(grep -ac "HELIX-RESCUE: waiting for the person" "$SERIAL")
  datos_after=$($JUDGE partition-sha "$DISK" helix-data)
  picture "$DIR/m3/rescue.png"
  printf '{"kernels when it waited": %s, "kernels 3 minutes later": %s, "QEMU still running": "%s", "times it said it waits": %s, "Datos sha256 when it waited": "%s", "Datos sha256 3 minutes later": "%s"}\n' \
    "$kernels" "$kernels_after" "$alive" "$waits" "$datos_before" "$datos_after" > "$DIR/m3-wait.json"
  cat "$DIR/m3-wait.json"
  echo "[rescue] $(date +%T) m3: typing e and Enter"
  monitor "sendkey e"
  monitor "sendkey ret"
  if wait_for "$DONE 2" 120; then result=done; else result=no-version-2; fi
fi
stop "$result"
$JUDGE measure "$DISK" "$DIR/m3-disk.json"
$JUDGE facts "$DISK" "$DIR/m3-facts.jsonl"
$JUDGE verify-slots "$DISK" "$DIR/m3-slots.json"
rm -f "$DISK" "$GOOD"

$JUDGE rescue "$OUT"
