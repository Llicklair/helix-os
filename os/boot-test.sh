#!/usr/bin/env bash
# Boots Hélix Live in QEMU (UEFI with OVMF, no network) and waits on the serial console for
# the checks that run inside it (docs/sistema.md): the boot self-test (A3), the quiet check
# (C2), the desktop check (D2, D3), the user check (G2-G4) and the first boot's assistant (hito
# I), to which it sends one key through the monitor when it says it is ready for it (I2). Then
# it takes a picture of the first screen, the desktop (D1), and of the second console, helix
# top (A4).
#   boot-test.sh <disk image> <out dir> [minutes]     CHECKS="SELFTEST QUIET" waits on fewer
# With POWER=1 the machine gets the helix.powertest credential: the desktop's shell is
# asked to power it off (G1), and the boot passes if it goes down by itself.
set -uo pipefail

DISK=$1
OUT=$2
MINUTES=${3:-40}
# Hito M: BOOT-GOOD too, so that a boot the test ends has given its entry its tries back (every
# boot counts: three boots cut before it would leave the slot without tries).
CHECKS=${CHECKS:-SELFTEST QUIET DESKTOP USER SETUP-CHECK BOOT-GOOD}
EXTRA=()
[ -n "${POWER:-}" ] && EXTRA=(-smbios type=11,value=io.systemd.credential:helix.powertest=1)
# Hito K: another Hélix disk in the same machine (ALSO=<image>, read-only), that must not be booted from.
[ -n "${ALSO:-}" ] && EXTRA+=(-drive file="$ALSO",format=raw,if=virtio,readonly=on)
. "$(dirname "$0")/firmware.sh"
firmware "/tmp/ovmf-vars-$$.fd"
mkdir -p "$OUT"
SERIAL=$OUT/serial.log
: > "$SERIAL"
echo "[boot] $(date +%T) QEMU, UEFI (OVMF, Secure Boot), KVM: $([ "$ACCEL" = kvm ] && echo yes || echo no, software)"
qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
  -drive file="$DISK",format=raw,if=virtio -nic none -display none -vga std \
  -serial file:"$SERIAL" -monitor unix:/tmp/qemu-monitor,server,nowait "${EXTRA[@]}" 2> "$OUT/qemu.err" &
QEMU=$!

monitor() {
  python3 - "$1" << 'EOF'
import socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect("/tmp/qemu-monitor")
time.sleep(0.3)
s.sendall((sys.argv[1] + "\n").encode())
time.sleep(1.5)
EOF
}

# A picture of what the screen shows now, as <out dir>/<name>.png.
picture() {
  monitor "screendump /tmp/$1.ppm"
  python3 - "/tmp/$1.ppm" "$OUT/$1.png" << 'EOF'
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
# P6 header: magic, width, height, maxval, then raw RGB
parts = data.split(maxsplit=4)
w, h = int(parts[1]), int(parts[2])
pixels = parts[4][: w * h * 3]
rows = b"".join(b"\x00" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))
chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
open(sys.argv[2], "wb").write(png)
print(f"[boot] picture: {sys.argv[2]} ({w}x{h})")
EOF
}

result=timeout
if [ -n "${POWER:-}" ]; then
  # G1: the machine has to go down by itself, after the desktop asked for it.
  for _ in $(seq $((MINUTES * 12))); do
    kill -0 $QEMU 2> /dev/null || break
    sleep 5
  done
  if kill -0 $QEMU 2> /dev/null; then
    result=timeout
  elif grep -aq "HELIX-POWER: the desktop asked to poweroff" "$SERIAL" && grep -aq "reboot: Power down" "$SERIAL"; then
    result=pass
  else
    result=fail
  fi
  echo "[boot] $(date +%T) the desktop powered the machine off: $result"
  grep -a "HELIX-POWER\|reboot: Power down" "$SERIAL" | grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | sed 's/\r//'
  kill $QEMU 2> /dev/null
  wait $QEMU 2> /dev/null
  echo "$result" > "$OUT/result.txt"
  [ "$result" = pass ]
  exit
fi
key_sent=no
for _ in $(seq $((MINUTES * 12))); do
  # Hito I2: the key that is `;` on an English keyboard, to the quick note.
  if [ "$key_sent" = no ] && grep -aq "HELIX-SETUP-CHECK: ready for the key" "$SERIAL"; then
    monitor "sendkey semicolon"
    key_sent=yes
    echo "[boot] $(date +%T) sent the key semicolon (I2)"
  fi
  # Every check has to pass; any one failing ends the boot.
  passed=yes
  for c in $CHECKS; do
    grep -aq "HELIX-$c: FAIL" "$SERIAL" && result=fail
    grep -aq "HELIX-$c: PASS" "$SERIAL" || passed=no
  done
  [ "$result" = fail ] && break
  [ "$passed" = yes ] && { result=pass; break; }
  kill -0 $QEMU 2> /dev/null || { result=qemu-exited; cat "$OUT/qemu.err"; break; }
  sleep 5
done
echo "[boot] $(date +%T) checks ($CHECKS): $result"
# What helix and the checks said, once each (systemd echoes the console lines with a timestamp).
grep -a "HELIX-\|helix: first boot\|helix: learned" "$SERIAL" | grep -av "^\[ *[0-9]" | sed 's/\r//'

if [ "$result" = pass ] || [ "$result" = fail ]; then
  sleep 5
  picture tty1                    # the desktop
  monitor "sendkey ctrl-alt-f2"   # the second console: helix top
  sleep 10
  picture tty2
fi
monitor quit > /dev/null 2>&1
wait $QEMU 2> /dev/null
echo "$result" > "$OUT/result.txt"
[ "$result" = pass ]
