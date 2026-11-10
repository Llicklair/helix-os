# Probe for hito M (not a test, not committed): build, then boot a copy with slot A without tries
# (B is empty), with two update disks, until the rescue waits; picture; then `a` + Enter (power off).
set -uo pipefail
bash /src/os/build.sh || exit 1
. /src/os/firmware.sh
O=/out/probe-m
rm -rf "$O" && mkdir -p "$O"
DISK=/work/probe-m.img
cp --sparse=always /work/helix-live.img "$DISK"
OFF=$(( $(sgdisk -i 1 "$DISK" | sed -n 's/^First sector: \([0-9]*\).*/\1/p') * 512 ))
ESP="$DISK@@$OFF"
mdir -/ -b -i "$ESP" ::/EFI/Linux
mren -i "$ESP" ::/EFI/Linux/helix-a+3.efi ::/EFI/Linux/helix-a+0-3.efi
mdir -/ -b -i "$ESP" ::/EFI/Linux
mtype -i "$ESP" ::/loader/loader.conf
firmware /tmp/ovmf-vars-probe-m.fd
SERIAL=$O/serial.log
: > "$SERIAL"
qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
  -drive file="$DISK",format=raw,if=virtio \
  -drive file=/work/update-unsigned.img,format=raw,if=virtio,readonly=on \
  -drive file=/work/update-2.img,format=raw,if=virtio,readonly=on \
  -nic none -display none -vga std -serial file:"$SERIAL" -monitor unix:/tmp/qemu-monitor-probe-m,server,nowait 2> "$O/qemu.err" &
Q=$!
mon() { python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); time.sleep(0.3); s.sendall((sys.argv[2] + "\n").encode()); time.sleep(1.5)' /tmp/qemu-monitor-probe-m "$1"; }
t0=$(date +%s)
for _ in $(seq 360); do
  grep -aq "HELIX-RESCUE: waiting for the person" "$SERIAL" && break
  kill -0 $Q 2> /dev/null || break
  sleep 5
done
echo "[probe] $(( $(date +%s) - t0 )) s until: $(grep -ac 'HELIX-RESCUE: waiting' "$SERIAL") waiting lines, $(grep -ac 'Linux version' "$SERIAL") kernels"
sed 's/\r/\n/g; s/\x1b\[[0-9;?]*[a-zA-Z]//g' "$SERIAL" | grep -a "LoaderInfo\|systemd-boot\|Error\|Failed\|HELIX-RESCUE\|HELIX-ROOT\|Kernel panic\|not found\|rescue" | grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | cut -c1-230 | head -60
if kill -0 $Q 2> /dev/null; then
  mon "screendump /tmp/probe-m.ppm"
  python3 - /tmp/probe-m.ppm "$O/rescue.png" << 'EOF'
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
parts = data.split(maxsplit=4)
w, h = int(parts[1]), int(parts[2])
pixels = parts[4][: w * h * 3]
rows = b"".join(b"\x00" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))
chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
open(sys.argv[2], "wb").write(png)
EOF
  mon "sendkey a"
  mon "sendkey ret"
  for _ in $(seq 24); do kill -0 $Q 2> /dev/null || break; sleep 5; done
  kill -0 $Q 2> /dev/null && { echo "[probe] still running after 'a'"; mon quit; } || echo "[probe] QEMU ended after 'a'"
fi
wait $Q 2> /dev/null
grep -a "HELIX-RESCUE: the person\|powering off" "$SERIAL" | grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX"
rm -f "$DISK"
