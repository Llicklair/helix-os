# Probe 2 for hito M (not a test, not committed): after the first pass's restart that came back,
# build, then boot a copy with slot A without tries (B empty) and update 2, until the rescue waits;
# then `e` + Enter: it has to write version 2 into B, restart, and version 2 has to come up.
set -uo pipefail
sed "s/ panic=10\"/ panic=10 systemd.log_level=debug\"/" /src/os/build.sh > /tmp/build-debug.sh && grep -c "log_level=debug" /tmp/build-debug.sh && bash /tmp/build-debug.sh > /out/probe-m5-build.log 2>&1 || { tail -20 /out/probe-m5-build.log; exit 1; }
. /src/os/firmware.sh
O=/out/probe-m5
rm -rf "$O" && mkdir -p "$O"
DISK=/work/probe-m.img
cp --sparse=always /work/helix-live.img "$DISK"
OFF=$(( $(sgdisk -i 1 "$DISK" | sed -n 's/^First sector: \([0-9]*\).*/\1/p') * 512 ))
ESP="$DISK@@$OFF"
mren -i "$ESP" ::/EFI/Linux/helix-a+3.efi ::/EFI/Linux/helix-a+0-3.efi
mdir -/ -b -i "$ESP" ::/EFI/Linux
firmware /tmp/ovmf-vars-probe-m2.fd
SERIAL=$O/serial.log
: > "$SERIAL"
qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
  -drive file="$DISK",format=raw,if=virtio \
  -drive file=/work/update-2.img,format=raw,if=virtio,readonly=on \
  -nic none -display none -vga std -serial file:"$SERIAL" -monitor unix:/tmp/qemu-monitor-probe-m2,server,nowait 2> "$O/qemu.err" &
Q=$!
mon() { python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); time.sleep(0.3); s.sendall((sys.argv[2] + "\n").encode()); time.sleep(1.5)' /tmp/qemu-monitor-probe-m2 "$1"; }
wait_for() { for _ in $(seq $(($2 * 12))); do grep -aqE "$1" "$SERIAL" && return 0; kill -0 $Q 2> /dev/null || return 1; sleep 5; done; return 2; }
wait_for "HELIX-RESCUE: waiting for the person" 20; echo "[probe2] $(date +%T) the rescue waits ($?)"
mon "sendkey e"
mon "sendkey ret"
wait_for "done on version 2|still here after" 40; echo "[probe2] $(date +%T) after e: $?"
mon quit
wait $Q 2> /dev/null
sed 's/\r//' "$SERIAL" | grep -a "HELIX-RESCUE: \|reboot: \|Linux version\|HELIX-UPDATE\|HELIX-HEALTH\|HELIX-BOOT-GOOD\|done on version" | grep -av "^\[ *[0-9]*\.[0-9]*\] HELIX" | cut -c1-200
python3 /src/os/update-judge.py facts "$DISK" "$O/facts.jsonl"
python3 -c 'import json, sys; [print({k: r.get(k) for k in ("version", "slot", "ordering_cycles", "boot_good", "boot_good_unit", "boot_good_journal")}) for r in map(json.loads, open(sys.argv[1])) if r["kind"] == "boot"]' "$O/facts.jsonl"
rm -f "$DISK"
