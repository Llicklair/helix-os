#!/usr/bin/env bash
# ampliacion.md, S2: the system's settings, on Hélix, through ui/serve.py as the page asks them.
# Runs inside the Hélix Live builder container, with kernel/out at /out and the kernel folder at
# /k, after the disk is made (it needs /usr/share/helix/settings-check.py, helix-volume, the shell's
# files and tzdata on the disk: see the report of R2 and S2).
#
# 1. One boot with settings.boot saying s2 (tests_settings.rs), with a data volume (V1) and QEMU's
#    virtio-sound playing to /out/s2-sound.wav: S2.4 «Acerca de» against /proc, S2.2 the bar's
#    clock against BusyBox's date in the person's zone, S2.1 the signal at half, muted and at 100;
#    s2.py looks at the WAV.
# 2. Two boots, as kernel/e1.sh: settings.boot says s2-poweroff, then s2-reboot; POST /power, and
#    QEMU (with -no-reboot) has to end with exit 0 and QMP's SHUTDOWN guest-shutdown, then
#    guest-reset (S2.3).
#   bash /k/s2.sh                     (S2_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-s2
HOME_IMG=/tmp/s2-home.img
LIMIT=${S2_TIMEOUT:-1800}
fail=0
bad() {
  echo "[s2] $*"
  fail=1
}
boot() {
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo "$1" > "$ESP/HELIX/PROGRAMS/settings.boot"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-s2.fd
  rm -f /tmp/qmp-s2.sock "$OUT/s2-$1.log"
}
QEMU=(qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-s2.fd
  -drive "format=raw,file=fat:rw:$ESP"
  -drive "if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img"
  -device virtio-blk-pci,drive=disk,disable-legacy=on
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 -display none -vga std)

# 1. The settings, the sound and the About.
python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 64 || exit 1
boot s2
rm -f "$OUT/s2-sound.wav"
timeout "$LIMIT" "${QEMU[@]}" \
  -drive if=none,id=home,format=raw,file=$HOME_IMG -device virtio-blk-pci,drive=home,disable-legacy=on \
  -audiodev "wav,id=snd0,path=$OUT/s2-sound.wav,out.frequency=48000,out.channels=2,out.format=s16" \
  -device virtio-sound-pci,audiodev=snd0 \
  -serial "file:$OUT/s2-s2.log" -qmp unix:/tmp/qmp-s2.sock,server=on,wait=off
code=$?
grep -a "HELIX-KERNEL: settings\|HELIX-SETTINGS\|HELIX-S2\|S2\.[0-9]" "$OUT/s2-s2.log" | sed "s/\r//; s/^/  /"
echo "[s2] the settings' boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/s2-s2.log"; then
  bad "the settings' boot did not pass"
fi
python3 /k/s2.py volume "$OUT/s2-sound.wav" || bad "S2.1: the WAV is not the signal at half, silence, and the signal"

# 2. Powering off and rebooting from the desktop.
for action in poweroff reboot; do
  boot "s2-$action"
  rm -f "$OUT/s2-$action-events.log"
  timeout "$LIMIT" "${QEMU[@]}" -serial "file:$OUT/s2-s2-$action.log" -qmp unix:/tmp/qmp-s2.sock,server=on,wait=off &
  qemu=$!
  python3 /k/e1.py watch /tmp/qmp-s2.sock "$OUT/s2-$action-events.log" &
  watcher=$!
  wait $qemu
  code=$?
  wait $watcher
  grep -a "HELIX-SETTINGS\|HELIX-S2\|helix-launch\|power:" "$OUT/s2-s2-$action.log" | sed "s/\r//; s/^/  /"
  reason=$(grep -o '"reason": "[a-z-]*"' "$OUT/s2-$action-events.log" | head -1)
  want=guest-shutdown
  [ "$action" = reboot ] && want=guest-reset
  echo "[s2] POST /power $action: QEMU exit $code, QMP's SHUTDOWN $reason (wanted $want)"
  [ "$code" = 0 ] && echo "$reason" | grep -q "$want" || bad "S2.3 $action: the machine did not go as it should"
done
[ "$fail" = 0 ]
