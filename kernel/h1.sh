#!/usr/bin/env bash
# ampliacion.md, H1: sound on a PC's Intel HD Audio. QEMU's intel-hda with its output codec,
# hda-output, and what it plays in a WAV file, on Hélix and on Linux. Runs inside the Hélix Live
# builder container, with kernel/out at /out, the kernel folder at /k and the helix-os-work volume
# at /work, after the disk is made; kernel/run.sh downloaded linux-modules-extra (SOUND_DEB) and
# aplay's three packages (ALSA_UTILS_DEB, LIBASOUND_DEB, LIBASOUND_DATA_DEB) to /out/sound, their
# SHA-256 checked, and N6's glibc (LIBC_DEB) is in /out/packages.
#
# 1. Hélix: the sealed disk and kernel, with the boot file h1.boot (tests_h1.rs), and QEMU's
#    intel-hda with hda-output playing to /out/h1-helix.wav: linux-check sonido, then helix-sound
#    with helix-play /tmp/h1.wav (linux-check onda h1: D4's signal a and half a second of silence).
# 2. Linux: Ubuntu's 6.8 (the helix-os-work volume), booted with OVMF, its init kernel/h1-init.sh,
#    with BusyBox, linux-check, ALSA's modules, snd-hda-intel and the generic codec driver, and
#    aplay with its libasound, its configuration and glibc, playing the same /tmp/h1.wav to
#    /out/h1-linux.wav.
# 3. h1.py: in each WAV, the file's signal whole, sample for sample, and only zeros besides (in
#    Hélix's, before it, linux-check sonido's signal, in order); the same signal in both. The
#    Hélix boot's own checks have to pass. H1.3 is D4's own test, unchanged (ONLY=D4).
#   bash /k/h1.sh                     (H1_TIMEOUT: each boot cut at so many seconds, 1800)
set -uo pipefail
OUT=/out
ESP=/tmp/esp-h1
LIMIT=${H1_TIMEOUT:-1800}
# Linux's modules, out of linux-modules-extra (the same package as D4), and aplay's packages and
# N6's glibc, as they were fixed.
SOUND_DEB=${SOUND_DEB:-linux-modules-extra-6.8.0-149-generic_6.8.0-149.149_amd64.deb}
ALSA_UTILS_DEB=${ALSA_UTILS_DEB:-alsa-utils_1.2.9-1ubuntu5_amd64.deb}
LIBASOUND_DEB=${LIBASOUND_DEB:-libasound2t64_1.2.11-1ubuntu0.3_amd64.deb}
LIBASOUND_DATA_DEB=${LIBASOUND_DATA_DEB:-libasound2-data_1.2.11-1ubuntu0.3_all.deb}
LIBC_DEB=${LIBC_DEB:-libc6_2.39-0ubuntu8.9_amd64.deb}
# Each module of linux-modules-extra, under kernel/ of its modules, and its SHA-256: in the order
# they need each other, after ALSA's core of the base modules.
HDA_MODULES="
sound/hda/snd-hda-core 1d8be0892fa13bfcda96766de244ec42c5a3f773e04e9ef0b1a6f4ffe2774384
sound/pci/hda/snd-hda-codec 216dc9d5b07efd623521c634f814d1f6e9cfcc0af76995b2b5c5b3edab27a96a
sound/hda/snd-intel-sdw-acpi b87d2f54f18924d22840feb217ebba7126633354aa62bdc2c34228d54632cc9e
sound/hda/snd-intel-dspcfg e3bc4dec0bfe3d2fcc21815bb40329c0c64885aa54c337fe5dea53aaa4c58edf
sound/pci/hda/snd-hda-codec-generic 68a88f8402bbf3904180346ab03d8d64ff251e2fba17a08304502b2af17cd40e
sound/pci/hda/snd-hda-intel 2e5d3cfe6b12647f7c97ba225e9605d9c5a4194f17dc0eb8685d0a3d49e6e6fe
"
fail=0
bad() {
  echo "[h1] $*"
  fail=1
}
# What QEMU plays goes to a WAV at 48000 Hz, stereo, 16 bits: what the tests play, so QEMU does
# not resample it. The codec without QEMU's mixer: with it, the codec's amplifiers become QEMU's
# volume, and how much that scales the samples at 0 dB is QEMU's choice, not the specification's.
SOUND() {
  echo -audiodev "wav,id=snd0,path=$OUT/h1-$1.wav,out.frequency=48000,out.channels=2,out.format=s16" \
    -device intel-hda -device hda-output,audiodev=snd0,mixer=off
}
FIRMWARE() {
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "/tmp/vars-$1.fd"
  echo -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive "if=pflash,format=raw,file=/tmp/vars-$1.fd"
}

# 1. Hélix.
rm -rf "$ESP" && cp -r "$OUT/esp" "$ESP" && rm -f "$ESP/HELIX/PROGRAMS/only"
echo 1 > "$ESP/HELIX/PROGRAMS/h1.boot"
rm -f "$OUT/h1-serial.log" "$OUT/h1-helix.wav"
# shellcheck disable=SC2046
timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot $(FIRMWARE h1h) \
  -drive format=raw,file=fat:rw:$ESP \
  -drive if=none,id=disk,format=raw,readonly=on,file=$OUT/disk.img \
  -device virtio-blk-pci,drive=disk,disable-legacy=on $(SOUND helix) \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -display none -vga std -serial file:$OUT/h1-serial.log -monitor none 2> /tmp/h1-qemu-helix.err
code=$?
grep -a "HELIX-" "$OUT/h1-serial.log" 2> /dev/null | sed "s/\r//; s/^/  /"
sed "s/^/  qemu: /" /tmp/h1-qemu-helix.err
echo "[h1] Hélix's boot: QEMU exit $code"
if [ "$code" != 33 ] || ! grep -aq "HELIX-KERNEL: PASS" "$OUT/h1-serial.log"; then
  bad "Hélix's boot did not pass"
fi

# 2. Linux.
KERNEL=$(ls /work/root/boot/vmlinuz-* 2> /dev/null | sort -V | tail -1)
MODULES=$(ls -d /work/root/lib/modules/*/kernel 2> /dev/null | sort -V | tail -1)
missing=""
for f in "sound/$SOUND_DEB" "sound/$ALSA_UTILS_DEB" "sound/$LIBASOUND_DEB" "sound/$LIBASOUND_DATA_DEB" "packages/$LIBC_DEB"; do
  [ -f "$OUT/$f" ] || missing="$missing $f"
done
if [ -z "$KERNEL" ] || [ -z "$MODULES" ] || [ -n "$missing" ]; then
  bad "no Linux kernel or modules (bash os/os.sh), or not downloaded (ONLY=H1 bash kernel/run.sh):$missing; not compared"
else
  version=$(basename "$(dirname "$MODULES")")
  ROOT=/tmp/h1-root
  rm -rf "$ROOT" /tmp/h1-mods /tmp/h1-debs
  mkdir -p "$ROOT/usr/bin" "$ROOT/lib64" "$ROOT/usr/lib/x86_64-linux-gnu" "$ROOT/usr/share" /tmp/h1-mods /tmp/h1-debs/extra /tmp/h1-debs/all
  cp /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check "$ROOT/usr/bin/"
  # The modules out of linux-modules-extra, each checked.
  members=()
  while read -r m sha; do
    [ -n "$m" ] && members+=("./lib/modules/$version/kernel/$m.ko.zst")
  done <<< "$HDA_MODULES"
  dpkg-deb --fsys-tarfile "$OUT/sound/$SOUND_DEB" | tar -x -C /tmp/h1-debs/extra "${members[@]}" || exit 1
  mods=()
  for m in soundcore core/snd core/snd-timer core/snd-pcm core/snd-hwdep; do
    mods+=("$MODULES/sound/$m.ko.zst")
  done
  while read -r m sha; do
    [ -n "$m" ] || continue
    f=/tmp/h1-debs/extra/lib/modules/$version/kernel/$m.ko.zst
    echo "$sha  $f" | sha256sum -c --quiet - || exit 1
    mods+=("$f")
  done <<< "$HDA_MODULES"
  # aplay, libasound and its configuration, and glibc: the files themselves, not their links.
  for d in "sound/$ALSA_UTILS_DEB" "sound/$LIBASOUND_DEB" "sound/$LIBASOUND_DATA_DEB" "packages/$LIBC_DEB"; do
    dpkg-deb -x "$OUT/$d" /tmp/h1-debs/all || exit 1
  done
  ALL=/tmp/h1-debs/all
  cp "$ALL/usr/bin/aplay" "$ROOT/usr/bin/"
  for l in libasound.so.2 libc.so.6 libm.so.6; do
    cp -L "$ALL/usr/lib/x86_64-linux-gnu/$l" "$ROOT/usr/lib/x86_64-linux-gnu/" || exit 1
  done
  cp -L "$ALL/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2" "$ROOT/lib64/" || exit 1
  cp -rL "$ALL/usr/share/alsa" "$ROOT/usr/share/" || exit 1
  python3 /k/d5.py cpio "$ROOT" /k/h1-init.sh /tmp/h1.cpio "${mods[@]}" || exit 1
  rm -f "$OUT/h1-linux.log" "$OUT/h1-linux.wav"
  # Without SMAP, as kernel/linux-bench/boot.sh boots it (hito N10).
  # shellcheck disable=SC2046
  timeout "$LIMIT" qemu-system-x86_64 -machine q35 -cpu max,-smap -m 1024 -no-reboot $(FIRMWARE h1l) \
    -kernel "$KERNEL" -initrd /tmp/h1.cpio -append "console=ttyS0 quiet loglevel=1 panic=-1" $(SOUND linux) \
    -display none -vga std -serial file:$OUT/h1-linux.log -monitor none 2> /tmp/h1-qemu-linux.err
  grep -a "HELIX-H1-LINUX\|modulo" "$OUT/h1-linux.log" 2> /dev/null | sed "s/\r//; s/^/  /"
  sed "s/^/  qemu: /" /tmp/h1-qemu-linux.err
  grep -aq "HELIX-H1-LINUX: done" "$OUT/h1-linux.log" || bad "Linux's boot did not end its steps"
  grep -aq "HELIX-H1-LINUX: aplay ended with 0" "$OUT/h1-linux.log" || bad "aplay did not end well"

  # 3. Linux's WAV, and the same signal in both (H1.2).
  python3 /k/h1.py signal "$OUT/h1-linux.wav" || bad "Linux's WAV does not have the file's samples"
  python3 /k/h1.py same "$OUT/h1-helix.wav" "$OUT/h1-linux.wav" || bad "the signal is not the same in Hélix's WAV and Linux's"
fi
# 3. Hélix's WAV (H1.1).
python3 /k/h1.py signal "$OUT/h1-helix.wav" --helix || bad "Hélix's WAV does not have the file's samples"
echo "[h1] H1.3, D4 with virtio-snd: its own test, ONLY=D4 RUNS=0 bash kernel/run.sh"
[ "$fail" = 0 ]
