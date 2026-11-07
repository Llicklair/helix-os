#!/usr/bin/env bash
# ampliacion.md, D4: sound, QEMU's virtio-sound with what it plays in a WAV file, on Hélix and on
# Linux. Runs inside the Hélix Live builder container, with kernel/out at /out, the kernel folder
# at /k and the helix-os-work volume at /work, after the disk is made; kernel/run.sh downloaded
# linux-modules-extra (SOUND_DEB, its SHA-256 checked) to /out/sound.
#
# 1. Hélix: the sealed disk and kernel, with the boot file d4.boot (tests_d4.rs), and QEMU's
#    virtio-sound-pci playing to /out/d4-helix.wav: linux-check sonido, then helix-sound with two
#    helix-play at once.
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/d4-init.sh,
#    with BusyBox, linux-check, ALSA's modules and virtio_snd, playing to /out/d4-linux.wav:
#    linux-check sonido.
# 3. d4.py: the lines "D4 ..." the same on both; in each WAV, the signal whole, sample for sample;
#    in Hélix's, after it, the server's two signals and their sum. The Hélix boot's own checks
#    have to pass.
#   bash /k/d4.sh                     (D4_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-d4
LIMIT=${D4_TIMEOUT:-1800}
# Linux's virtio_snd, out of linux-modules-extra, as the package and the module were fixed.
SOUND_DEB=${SOUND_DEB:-linux-modules-extra-6.8.0-149-generic_6.8.0-149.149_amd64.deb}
VIRTIO_SND_SHA256=5cc756c9d8314c1552f7e231aa19b43d06847579bc04d50a7ba5c8cbbe2e9b93
fail=0
bad() {
  echo "[d4] $*"
  fail=1
}
# What QEMU plays goes to a WAV at 48000 Hz, stereo, 16 bits: what the tests play, so QEMU does
# not resample it.
SOUND() {
  echo -audiodev "wav,id=snd0,path=$OUT/d4-$1.wav,out.frequency=48000,out.channels=2,out.format=s16" \
    -device virtio-sound-pci,audiodev=snd0
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/d4.boot"
rm -f "$OUT/d4-serial.log" "$OUT/d4-helix.wav"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE d4h) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on $(SOUND helix) \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/d4-serial.log -monitor none 2> /tmp/d4-qemu-helix.err
code=$?
grep -a "HELIX-\|^virtio-snd" "$OUT/d4-serial.log" | sed "s/\r//; s/^/  /"
grep -v "virtio-sound.in" /tmp/d4-qemu-helix.err | sed "s/^/  qemu: /"
echo "[d4] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/d4-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULES=$(ls -d /work/root/lib/modules/*/kernel 2> /dev/null | sort -V | tail -1)
if [ -z "$KERNEL" ] || [ -z "$MODULES" ] || [ ! -f "$OUT/sound/$SOUND_DEB" ]; then
  bad "no Linux kernel, modules or linux-modules-extra (bash os/os.sh, ONLY=D4 bash kernel/run.sh): not compared"
else
  rm -rf /tmp/d4-root /tmp/d4-mods && mkdir -p /tmp/d4-root/usr/bin /tmp/d4-mods
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check /tmp/d4-root/usr/bin/
  dpkg-deb --fsys-tarfile "$OUT/sound/$SOUND_DEB" \
    | tar -xO "./lib/modules/$(basename "$(dirname "$MODULES")")/kernel/sound/virtio/virtio_snd.ko.zst" > /tmp/d4-mods/virtio_snd.ko.zst
  echo "$VIRTIO_SND_SHA256  /tmp/d4-mods/virtio_snd.ko.zst" | sha256sum -c --quiet - || exit 1
  # In the order they need each other: ALSA's core first, then the card's driver.
  mods=()
  for m in soundcore core/snd core/snd-timer core/snd-pcm; do
    mods+=("$MODULES/sound/$m.ko.zst")
  done
  mods+=(/tmp/d4-mods/virtio_snd.ko.zst)
  python3 /k/d5.py cpio /tmp/d4-root /k/d4-init.sh /tmp/d4.cpio "${mods[@]}" || exit 1
  rm -f "$OUT/d4-linux.log" "$OUT/d4-linux.wav"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE d4l) \
    -kernel "$KERNEL" -initrd /tmp/d4.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" $(SOUND linux) \
    -display none -vga std -serial file:$OUT/d4-linux.log -monitor none 2> /tmp/d4-qemu-linux.err
  grep -a "HELIX-D4-LINUX\|modulo\|^D4 " "$OUT/d4-linux.log" | sed "s/\r//; s/^/  /"
  grep -v "virtio-sound.in" /tmp/d4-qemu-linux.err | sed "s/^/  qemu: /"
  grep -aq "HELIX-D4-LINUX: done" "$OUT/d4-linux.log" || bad "Linux's boot did not end its steps"

  # 3. The same on both.
  python3 /k/d4.py compare "$OUT/d4-serial.log" "$OUT/d4-linux.log" || bad "not the same as Linux"
  python3 /k/d4.py signal "$OUT/d4-linux.wav" || bad "Linux's WAV does not have the signal"
fi
python3 /k/d4.py signal "$OUT/d4-helix.wav" --server || bad "Hélix's WAV does not have what it played"
[ "$fail" = 0 ]
