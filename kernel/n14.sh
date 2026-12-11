#!/usr/bin/env bash
# docs/nucleo.md, N14: the person's boot, learning and then watching (N14.3 and N14.4, while they
# are built: a development boot, never a batch). Runs inside the Hélix Live builder container,
# with kernel/out at /out and the kernel folder at /k, after the disk is made.
#
# Three system boots (`system.boot`, and no test file: startup::run, as a person's) of the sealed
# disk with the same data volume, empty at first (with /ana, 1001, 0700, as L1's):
#   1. the first boot learns: ana enters, skips the first boot's assistant and stays; 120 s of her
#      use later the kernel trains, keeps what it learned in /home/.helix/immune and watches;
#   2. the next boot watches from the start with what was kept; ana enters and uses the desktop
#      (E2 of N13, lock and unlock, log out and in again), and every escalation is counted (N14.4:
#      none above "log"); then an intruder from the Terminal (N14.5), and «Apagar»;
#   3. the same again (N14.4 asks for two boots after the first), ending with «Reiniciar» (N14.8).
# With IMAGE=1 (kernel/run.sh made out/helix.img), the two boots are of the image a person boots,
# alone (N14.1): no boot folder beside it, nobody on it; the first boot makes the first person at
# the greeter (N14.2), Marta, and the second enters as her.
#   bash /k/n14.sh                    (N14_TIMEOUT: each boot cut at so many seconds, 3600)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-n14
HOME_IMG=/tmp/n14-home.img
LIMIT=${N14_TIMEOUT:-3600}
fail=0
bad() {
  echo "[n14] $*"
  fail=1
}
mkdir -p "$OUT/n14"
rm -f "$OUT"/n14/*.ppm
if [ "${IMAGE:-0}" = 1 ]; then
  [ -f "$OUT/helix.img" ] || { echo "[n14] no out/helix.img: IMAGE=1 bash kernel/run.sh makes it"; exit 1; }
  cp "$OUT/helix.img" /tmp/n14.img
  echo "[n14] the image a person boots, alone: SHA-256 $(sha256sum < "$OUT/helix.img" | cut -d" " -f1)"
  DRIVES="-drive if=none,id=disk,format=raw,file=/tmp/n14.img -device virtio-blk-pci,drive=disk,disable-legacy=on"
  WHO=i
else
  python3 /k/helixfs.py "$HOME_IMG" --empty --version 3 --free-mib 128 --folder /ana --owner /ana=1001:1001:0700 || exit 1
  rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
  echo system > "$ESP/HELIX/PROGRAMS/system.boot"
  DRIVES="-drive format=raw,file=fat:rw:$ESP -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img -device virtio-blk-pci,drive=disk,disable-legacy=on -drive if=none,id=home,format=raw,file=$HOME_IMG -device virtio-blk-pci,drive=home,disable-legacy=on"
  WHO=
fi
for boot in 1 2 3; do
  serial="$OUT/n14-serial-$boot.log"
  cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars-n14.fd
  rm -f /tmp/qmp-n14.sock "$serial"
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 2048 -no-reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=/tmp/vars-n14.fd \
    $DRIVES \
    -device virtio-keyboard-pci,id=kbd0,disable-legacy=on -device virtio-tablet-pci,id=tab0,disable-legacy=on \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -display none -vga std -serial file:$serial -qmp unix:/tmp/qmp-n14.sock,server=on,wait=off &
  qemu=$!
  python3 /k/n14.py "$boot$WHO" /tmp/qmp-n14.sock "$serial" "$OUT/n14" "$LIMIT" || bad "boot $boot: the person could not do their part"
  wait $qemu
  echo "[n14] boot $boot: QEMU exit $?"
  # N14.8: what the note said just before powering off, on the data volume afterwards: «hola-n14»
  # from the first boot, and E2's «hola» after it from each of the others.
  if [ -n "$WHO" ]; then img=/tmp/n14.img; home=/marta; else img=$HOME_IMG; home=/ana; fi
  kept=$(python3 /k/n14-read.py "$img" --note "$home")
  echo "[n14] N14.8: the note on the data volume after powering off: $kept"
  want=hola-n14; [ "$boot" = 1 ] || want="hola-n14*hola"
  # shellcheck disable=SC2254
  case "$kept" in *$want*) ;; *) bad "N14.8: boot $boot: the note was lost when powering off" ;; esac
  if [ "$boot" != 1 ]; then
    # N14.4: there was activity, and nobody restrained, from what the Terminal kept before the intruder.
    python3 /k/n14-read.py "$img" "$home/n14-tareas.txt" > /tmp/n14-tareas.txt &&
      python3 /k/n14.py activity /tmp/n14-tareas.txt || bad "N14.4: boot $boot: no activity to show, or somebody restrained"
    # N14.6: what the desktop's page was told after N14.5, against what the kernel said.
    python3 /k/n14-read.py "$img" "$home/n14-estado.json" > /tmp/n14-estado.json &&
      python3 /k/n14.py shown /tmp/n14-estado.json "$serial" || bad "N14.6: boot $boot: the desktop does not show the kernel's immune system"
  fi
  if [ "$boot" = 1 ]; then
    # N14.10: the memory of what was learned: what is kept on the data volume, and what the trained
    # engines took of the kernel's heap (the kernel says it before and after training).
    echo "[n14] N14.10: what was learned, kept in /home/.helix/immune: linux $(python3 /k/n14-read.py "$img" /.helix/immune/linux --size) bytes, helix $(python3 /k/n14-read.py "$img" /.helix/immune/helix --size) bytes"
    grep -a "HELIX-IMMUNE: heap free" "$serial" | sed "s/\r//; s/^/[n14] N14.10: /"
  fi
  grep -a "HELIX-IMMUNE\|HELIX-KERNEL: immune\|HELIX-KERNEL: law\|HELIX-KERNEL: PANIC\|panicked" "$serial" | sed "s/\r//; s/^/  /"
done
[ "$fail" = 0 ]
