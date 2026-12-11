#!/usr/bin/env bash
# Builds the Hélix kernel and its UEFI loader, and boots them RUNS times (3 by default) in
# QEMU with OVMF, in the Hélix Live builder container (docs/nucleo.md, hitos N1 to N10).
# Each boot has to end with "HELIX-KERNEL: PASS". The Linux programs of hito N4 go on the
# boot partition, in \HELIX\PROGRAMS: BusyBox from Ubuntu's package (both SHA-256 checked)
# and linux-check. Then Linux runs in the same emulated machine: its measurements (N2.6,
# N3.6, N4.6) and the cases of N4, whose lines have to be the same, byte for byte, as in
# every boot of Hélix. Hito N5: the disk is made in helixfs by kernel/helixfs.py, and the
# host's SHA-256 of the image and of each file go on the boot partition (disk.sha256,
# disk.manifest); both machines get the image as their virtio-blk disk, and Linux the same
# tree in its initramfs. Hito N6: Ubuntu's glibc loader, glibc and coreutils go on the disk,
# out of their packages, with every SHA-256 checked. The N5 and N6 cases are compared as
# N4's, and so are hito N7's (BusyBox's sh, with sleep, yes and false on the disk too) and N8's
# (Ubuntu's libcrypto, sort and sha256sum, and linux-check, on the disk), and N9's (helixfs
# version 1: N4's BusyBox on the disk with /bin/sh a link to it, linux-check-wx, a copy of
# linux-check with leave to alternate W and X, and /tmp; on Linux, /tmp is a tmpfs), and N10's
# (Wine and its prefix, and two Windows programs: their lines are compared with Windows 10's,
# kernel/windows10.txt, too). Mejora 7 (docs/helixfs.md): after the normal boots, kernel/m7.sh
# boots a second disk, written, three times in a row; and Linux gets an ext4 disk of its own to
# measure fsync on. Mejora 8: then kernel/m8.sh, a chain of three boots of a disk with
# snapshots. Hito N11: the disk is made first, and the kernel is built with its seal
# (HELIX_SEAL); kernel/n11.sh boots two copies of the disk the host changed, and mejora 7's
# chain gets a kernel without a seal (out/unsealed). Mejora 9: helix-launch and its services on the
# disk. Mejora 10: /usr/bin/caja (linux-check by another name) and its profile,
# /etc/helix/profiles; Linux measures the same opens with Landlock. Mejora 11: kernel/m11.sh boots a
# disk that is written once, for its C3. Hito N15: the network test's tree (kernel/n15-tree.sh) on
# the disk, and kernel/n15.sh, its boot on Hélix and on Linux, after N13's. Last, the
# lines of code (N1.6).
#   ONLY=N10 RUNS=1 bash kernel/run.sh   one boot of N10 (N10, N11, M9, M10, M11 or M12) alone, while it is built (never a pass)
#   TRACE=1 ONLY=N10 RUNS=1 bash kernel/run.sh   the same, with the kernel's trace of Wine's calls
#   BOOT_TIMEOUT=900 ONLY=M9 RUNS=1 bash kernel/run.sh   the same, each boot of Hélix cut at 900 s (3600 by default)
#   DISK=nvme ONLY=N11 RUNS=1 bash kernel/run.sh   the same, with the disk an NVMe controller (ampliacion.md, D1)
#   DISK=ahci ONLY=N11 RUNS=1 bash kernel/run.sh   the same, with the disk a SATA one on AHCI (ampliacion.md, D6)
#   NIC=e1000 ONLY=N15 RUNS=0 bash kernel/run.sh   kernel/n15.sh with Intel's e1000 instead of virtio-net (D2)
#   NIC=rtl8139 ONLY=N15 RUNS=0 bash kernel/run.sh kernel/n15.sh with QEMU's RTL8139, whose driver is Linux's 8139cp.ko (N16, D4)
#   ONLY=SYS RUNS=1 bash kernel/run.sh   a boot of the system: helix-launch started by the kernel (S1 and after)
#   ONLY=N15 RUNS=0 bash kernel/run.sh   kernel/n15.sh alone, without the normal boots (N15_TIMEOUT=1800 s a boot)
#   ONLY=D5 RUNS=0 bash kernel/run.sh    kernel/d5.sh alone: USB, keyboard and mouse, on Hélix and Linux (ampliacion.md, D5)
#   ONLY=D7 RUNS=0 bash kernel/run.sh    kernel/d7.sh alone: the PS/2 keyboard, on Hélix and Linux (ampliacion.md, D7)
#   ONLY=D6 RUNS=0 bash kernel/run.sh    kernel/d6.sh alone: a SATA disk on AHCI, and mejora 7 on it (ampliacion.md, D6)
#   ONLY=D8 RUNS=0 bash kernel/run.sh    kernel/d8.sh alone: USB sticks, FAT32 and exFAT, on Hélix and Linux (ampliacion.md, D8; D8_TIMEOUT=1800 s a boot)
#   ONLY=V1 RUNS=0 bash kernel/run.sh    kernel/v1.sh alone: /home on a data volume, three boots, Hélix and Linux (ampliacion.md, V1)
#   ONLY=U1 RUNS=0 bash kernel/run.sh    kernel/u1.sh alone: users and the login, Hélix and Linux (ampliacion.md, U1)
#   ONLY=A1 RUNS=0 bash kernel/run.sh    kernel/a1.sh alone: installed programs the person approves (ampliacion.md, A1)
#   ONLY=A3 RUNS=0 bash kernel/run.sh    kernel/a3.sh alone: installing programs of Ubuntu with helix-get, the person approving (ampliacion.md, A3)
#   ONLY=R1 RUNS=0 bash kernel/run.sh    kernel/r1.sh alone: the network as a service, Hélix and Linux (ampliacion.md, R1)
#   ONLY=R2 RUNS=0 bash kernel/run.sh    kernel/r2.sh alone: the desktop with the network, through serve.py (ampliacion.md, R2)
#   ONLY=S2 RUNS=0 bash kernel/run.sh    kernel/s2.sh alone: the system settings, sound, clock, power, About (ampliacion.md, S2)
#   ONLY=B1 RUNS=0 bash kernel/run.sh    kernel/b1.sh alone: the system boot, into the greeter, the console behind (ampliacion.md, B1)
#   ONLY=L1 RUNS=0 bash kernel/run.sh    kernel/l1.sh alone: the greeter and each person's session (ampliacion.md, L1)
#   ONLY=N14 RUNS=0 bash kernel/run.sh   kernel/n14.sh alone: the person's boot learns, keeps it, and the next boot watches with it (nucleo.md, N14)
#   ONLY=N141 RUNS=0 bash kernel/run.sh  kernel/n141.py alone: the image a person boots, read by the host (nucleo.md, N14.1): no Linux
#                                     kernel, no account with a password, no test file; run twice, the second says whether it is the same bytes
#   ONLY=N16 RUNS=0 bash kernel/run.sh   kernel/n16.sh alone: Ubuntu's 8139cp.ko, untouched, run by linuxkpi with QEMU's RTL8139 (nucleo.md, N16)
#   ONLY=N17 RUNS=0 bash kernel/run.sh   kernel/n17.sh alone: virtio-win's netkvm.sys, untouched, run by ndiskpi with QEMU's virtio-net (nucleo.md, N17)
#   NIC=netkvm ONLY=N15 RUNS=0 bash kernel/run.sh  kernel/n15.sh with Hélix's virtio-net run by NetKVM (N17, W4)
#   ONLY=N18 RUNS=0 bash kernel/run.sh   kernel/n18.sh: the unification, the RTL8139 with 8139cp.ko and the virtio-net with NetKVM at once, wget and curl.exe through them (nucleo.md, N18)
#   ONLY=N147 RUNS=0 bash kernel/run.sh  kernel/n147.sh alone: «Instalar Hélix» from the person's session, and the installed disk booting alone
#                                     (nucleo.md, N14.7; it makes out/helix.img itself, N147_TIMEOUT=5400 s a boot)
#   ONLY=U2 RUNS=0 bash kernel/run.sh    kernel/u2.sh alone: passwords and new accounts (ampliacion.md, U2)
#   ONLY=F1 RUNS=0 bash kernel/run.sh    kernel/f1.sh alone: F1.2, F1.3 and T1.3, the person s files and terminal, two boots (ampliacion.md, F1)
#   ONLY=I1 RUNS=0 bash kernel/run.sh    kernel/i1.sh alone: the installer, to an empty disk, and a boot from it (ampliacion.md, I1)
#   ONLY=C1 RUNS=0 bash kernel/run.sh    kernel/c1.sh alone: windows of programs, on Hélix and Linux (ampliacion.md, C1)
#   ONLY=O1 RUNS=0 bash kernel/run.sh    kernel/o1.sh alone: GNOME s calculator and editor, the bus and the clipboard, on Hélix and Linux (O1)
#   ONLY=X1 RUNS=0 bash kernel/run.sh    kernel/x1.sh alone: programs of X11 on Xwayland, an X server each, on Hélix and Linux
#                                     (ampliacion.md, X1; X1_HELIX_ONLY=1 without Linux, X1_TIMEOUT=7200 each boot)
#   ONLY=W2 RUNS=0 bash kernel/run.sh    kernel/w2.sh alone: programs of Windows with windows, Wine on helix-display, on Hélix and Linux (ampliacion.md, W2)
#   ONLY=J1 RUNS=0 bash kernel/run.sh    kernel/j1.sh alone: Hélix's browser, HTTPS from outside, Hélix and Linux (ampliacion.md, J1)
#   ONLY=PREVIEW RUNS=0 bash kernel/run.sh   not a test: the system in a browser, http://localhost:8080 (kernel/preview.sh),
#                                     until the container helix-os-preview is stopped; PREVIEW_MODE=system (default: the greeter), console or desktop
#   ONLY=D4 RUNS=0 bash kernel/run.sh    kernel/d4.sh alone: sound, on Hélix and Linux (ampliacion.md, D4)
#   ONLY=H1 RUNS=0 bash kernel/run.sh    kernel/h1.sh alone: sound on HD Audio, on Hélix and Linux (ampliacion.md, H1)
#   ONLY=P1 RUNS=0 bash kernel/run.sh    kernel/p1.sh alone: the person's channel, QMP as the person (ampliacion.md, P1)
#   ONLY=BOTH PIECE=G1 RUN="/usr/bin/linux-check grupos" RUNS=0 bash kernel/run.sh   kernel/both.sh: one order on Hélix and on Linux
#   ONLY=K1 RUNS=0 bash kernel/run.sh    kernel/k1.sh alone: helix-term on the screen, QMP as the person (ampliacion.md, K1)
#   ONLY=E1 RUNS=0 bash kernel/run.sh    kernel/e1.sh alone: powering off and rebooting (ampliacion.md, E1)
#   ONLY=Z1 RUNS=0 bash kernel/run.sh    kernel/z1.sh alone: the light desktop, Hélix and Linux, and L1 for Z1.2 (Z1_L1=0 leaves it out; ampliacion.md, Z1)
#   ONLY=M14 RUNS=0 bash kernel/run.sh   kernel/m14.sh alone: the internal disks, only read, and the stick (docs/nucleo.md, mejora 14)
#   bash kernel/run.sh        RUNS=1 bash kernel/run.sh        M7_ONLY=1 bash kernel/run.sh        M8_ONLY=1 bash kernel/run.sh
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
# A pinned package of Ubuntu: from the archive (MIRROR, as in os/build.sh: a mirror near the
# development machine is much faster) or, once an update took that version out of the archive's
# pool, from Launchpad, which keeps every file Ubuntu published. The SHA-256 is checked after, as
# always: the same bytes either way.
fetch_deb() {
  curl -fsL --connect-timeout 20 --retry 2 -o "$1" "${MIRROR:-http://archive.ubuntu.com/ubuntu}/$2" && return
  rm -f "$1"
  curl -fsSL --connect-timeout 20 --retry 2 -o "$1" "https://launchpad.net/ubuntu/+archive/primary/+files/$(basename "$2")"
}
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
RUNS=${RUNS:-3}
# N14.7 (kernel/n147.sh) boots the image a person boots, so it is made whatever IMAGE says; and
# N14.1 (kernel/n141.py) reads it. Its SHA-256 is kept by the commit it was made from, for the
# second time it is made from the same one (with changes not committed, it says so in the name).
[ "${ONLY:-}" = N147 ] || [ "${ONLY:-}" = N141 ] && IMAGE=1
N141_FIRST=n141-$(git rev-parse --short HEAD 2> /dev/null || echo unknown)$(git diff --quiet HEAD 2> /dev/null || echo -changed).sha256
# Mejora 7 alone (the chain of kernel/m7.sh), without the normal boots or Linux: for working on it.
# And mejora 8 alone, the same (kernel/m8.sh).
M7_ONLY=${M7_ONLY:-0}
M8_ONLY=${M8_ONLY:-0}
# Hito N4.1: Ubuntu 24.04's busybox-static, as the package and its binary were fixed.
BUSYBOX_DEB=busybox-static_1.36.1-6ubuntu3.1_amd64.deb
BUSYBOX_DEB_SHA256=944b2728f53ceb3916cec2c962873c9951e612408099601751db2a0a5d81e0ed
BUSYBOX_SHA256=dbac288c29ba568459550a2da9e7ae0ded6b1fc728ee9fad3044c44e62d6ac14
# Hito N6: Ubuntu 24.04's glibc and coreutils, as the packages and their files were fixed.
LIBC_DEB=libc6_2.39-0ubuntu8.9_amd64.deb
LIBC_DEB_SHA256=ff5557d99b51f761c4b7c92368b9cc45565eda17df9bf9eb4b134d09825008be
COREUTILS_DEB=coreutils_9.4-3ubuntu6.3_amd64.deb
COREUTILS_DEB_SHA256=e1e9a17892be0cc83b7cea747edf331ffeb6d6c010b4db296e60d888e8e9274c
# Hito N8: the libcrypto Ubuntu's sort and sha256sum need.
LIBSSL_DEB=libssl3t64_3.0.13-0ubuntu3.16_amd64.deb
LIBSSL_DEB_SHA256=219f43b1cd836a4da550938db5fda93160d269d39a4edcf1f1ce698a470db797

echo "[kernel] build"
# The user programs first (hito N2): for the lower half, so not with the kernel's code model.
RUSTFLAGS="-C relocation-model=static" cargo build -q --release -p helix-user --target x86_64-unknown-none --target-dir target/user
# Hito N16: linuxkpi, the program that runs a driver of Linux (GPL-2.0-only, its own crate).
RUSTFLAGS="-C relocation-model=static" cargo build -q --release -p linuxkpi --features ring3 --target x86_64-unknown-none --target-dir target/user
cp target/user/x86_64-unknown-none/release/linuxkpi out/linuxkpi
# Hito N17: ndiskpi, the program that runs a driver of Windows (a program of helix-user).
cp target/user/x86_64-unknown-none/release/ndiskpi out/ndiskpi
# Linux's side of N2.6: a static program that is the whole of a Linux system's userspace.
# And linux-check, the Linux program of N4.2, the same file on both.
cargo build -q --release -p linux-bench -p linux-check -p helix-launch -p helix-api -p helix-display -p helix-sound -p helix-term -p helix-time -p helix-session -p helix-install -p helix-get --target x86_64-unknown-linux-musl
mkdir -p out/esp/EFI/BOOT out/esp/HELIX/PROGRAMS out/busybox out/packages
cp target/x86_64-unknown-linux-musl/release/linux-bench out/linux-bench
cp target/x86_64-unknown-linux-musl/release/helix-launch out/helix-launch
cp target/x86_64-unknown-linux-musl/release/helix-launchctl out/helix-launchctl
cp target/x86_64-unknown-linux-musl/release/helix-api target/x86_64-unknown-linux-musl/release/helix-mcp out/
cp target/x86_64-unknown-linux-musl/release/helix-display out/helix-display
cp target/x86_64-unknown-linux-musl/release/helix-sound target/x86_64-unknown-linux-musl/release/helix-play out/
cp target/x86_64-unknown-linux-musl/release/helix-volume target/x86_64-unknown-linux-musl/release/helix-time out/
cp target/x86_64-unknown-linux-musl/release/helix-session target/x86_64-unknown-linux-musl/release/helix-install out/
# ampliacion.md, A3: helix-get, which installs programs of Ubuntu.
cp target/x86_64-unknown-linux-musl/release/helix-get out/
# ampliacion.md, S2: the commit the disk is made from, for «Acerca de» (/etc/helix/version).
git rev-parse --short HEAD > out/version 2> /dev/null || echo unknown > out/version
# docs/nucleo.md, N19: the release, a number that only grows (/etc/helix/release): what the slots
# of an installed disk keep, and helix-update compares. HELIX_RELEASE=N makes another (N19's test).
echo "${HELIX_RELEASE:-1}" > out/release
# docs/nucleo.md, N20: with HELIX_KEYS (a folder made by os/keys.sh, outside the repository), the
# person's public keys go on the sealed disk (/etc/helix/keys, for helix-update), and kernel/sign.sh
# signs the loader and the kernel with db. Only the public keys are copied here.
rm -rf out/keys
if [ -n "${HELIX_KEYS:-}" ]; then
  mkdir -p out/keys && cp "$HELIX_KEYS/update.pem" "$HELIX_KEYS/db.crt" out/keys/ || exit 1
fi
cp target/x86_64-unknown-linux-musl/release/helix-term out/
cp target/x86_64-unknown-linux-musl/release/linux-check out/esp/HELIX/PROGRAMS/linux-check
if [ ! -f "out/busybox/$BUSYBOX_DEB" ]; then
  fetch_deb "out/busybox/$BUSYBOX_DEB" "pool/main/b/busybox/$BUSYBOX_DEB"
fi
echo "$BUSYBOX_DEB_SHA256  out/busybox/$BUSYBOX_DEB" | sha256sum -c --quiet -
for deb in "glibc/$LIBC_DEB $LIBC_DEB_SHA256" "coreutils/$COREUTILS_DEB $COREUTILS_DEB_SHA256" \
  "openssl/$LIBSSL_DEB $LIBSSL_DEB_SHA256"; do
  read -r pool sha <<< "$deb"
  file=out/packages/$(basename "$pool")
  [ -f "$file" ] || fetch_deb "$file" "pool/main/${pool:0:1}/$pool"
  echo "$sha  $file" | sha256sum -c --quiet -
done
# Hito N10: Wine's packages (kernel/wine-debs.txt), busybox-w32, windows-check, and Wine's prefix,
# made once by that same Wine's wineboot in a container (lab/wine/prefix.sh: Linux as a tool of
# the development machine), kept in out/wine/prefix.tar.
BUSYBOX_W32=busybox-w64-FRP-6354-g5f09fb446.exe
BUSYBOX_W32_SHA256=95343c871869cc0ab57ecec26b2f9af0370eb9c954f7e5ddd017163e4e0d09a0
mkdir -p out/wine
grep -v '^#' wine-debs.txt | while read -r sha pool; do
  file=out/packages/$(basename "$pool")
  [ -f "$file" ] || fetch_deb "$file" "$pool"
  echo "$sha  $file" | sha256sum -c --quiet -
done
# Hito N12: the Wayland programs of Ubuntu and their libraries (kernel/n12-debs.txt).
grep -v '^#' n12-debs.txt | while read -r sha pool; do
  file=out/packages/$(basename "$pool")
  [ -f "$file" ] || fetch_deb "$file" "$pool"
  echo "$sha  $file" | sha256sum -c --quiet -
done
# Hito N13: the desktop's packages of Ubuntu (kernel/n13-debs.txt); and, made once in a container
# (kernel/n13-build.sh: Linux as a tool of the development machine), what those packages make when
# they are installed, and the kiosk, kept in out/n13.
# The fifth batch: each piece's programs of Ubuntu, in its own list (kernel/apps/*.txt, the same
# format), go to the same tree.
{ cat n13-debs.txt; cat apps/*.txt 2> /dev/null || true; } | grep -v '^#' | grep . | while read -r sha pool; do
  file=out/packages/$(basename "$pool")
  [ -f "$file" ] || fetch_deb "$file" "$pool"
  echo "$sha  $file" | sha256sum -c --quiet -
done
# Hito N15: Python 3.12 of Ubuntu, for the network's test (kernel/n15-debs.txt).
grep -v '^#' n15-debs.txt | while read -r sha pool; do
  file=out/packages/$(basename "$pool")
  [ -f "$file" ] || fetch_deb "$file" "$pool"
  echo "$sha  $file" | sha256sum -c --quiet -
done
# ampliacion.md, D4: Linux's virtio_snd is in linux-modules-extra (113 MB), only for the boot of
# sound, kernel/d4.sh, which takes the module out and checks it.
SOUND_DEB=linux-modules-extra-6.8.0-149-generic_6.8.0-149.149_amd64.deb
SOUND_DEB_SHA256=0b890878fb95315151299fa4106f86be206ddd77a3116ffff18a02f01b83a5a6
# ampliacion.md, D8: the exfat module of Linux is in the same package.
if [ "${ONLY:-}" = D4 ] || [ "${ONLY:-}" = H1 ] || [ "${ONLY:-}" = D8 ]; then
  mkdir -p out/sound
  [ -f "out/sound/$SOUND_DEB" ] || fetch_deb "out/sound/$SOUND_DEB" "pool/main/l/linux/$SOUND_DEB"
  echo "$SOUND_DEB_SHA256  out/sound/$SOUND_DEB" | sha256sum -c --quiet -
fi
# Hito N16: Ubuntu's 8139cp.ko, untouched, is in linux-modules (39 MB), only for the boot of a
# driver of Linux, kernel/n16.sh; the disk carries it then (tests_n16.rs checks its SHA-256).
N16_DEB=linux-modules-6.8.0-155-generic_6.8.0-155.155_amd64.deb
N16_DEB_SHA256=724188657b98fa17f6d7119d19bacdc51128865e01434a7578255f8a92d0fee8
# N16, D4 and D7: the Linux that is the yardstick runs the same kernel the module is for, so that
# both machines have the same 8139cp.ko (kernel/n15.sh with NIC=rtl8139).
N16_IMAGE_DEB=linux-image-unsigned-6.8.0-155-generic_6.8.0-155.155_amd64.deb
N16_IMAGE_DEB_SHA256=37142e8a90eeaca30d0b1c8ffe53ea6996be0d676772e9b618da7a4adb18262f
# N17, W4: with NIC=netkvm, the Linux of the yardstick is the same kernel (its virtio_net is built in).
# N18: both drivers at once, so the module too.
if [ "${ONLY:-}" = N16 ] || [ "${ONLY:-}" = N18 ] || [ "${NIC:-}" = rtl8139 ] || [ "${NIC:-}" = netkvm ]; then
  mkdir -p out/n16
  [ -f "out/n16/$N16_DEB" ] || fetch_deb "out/n16/$N16_DEB" "pool/main/l/linux/$N16_DEB"
  echo "$N16_DEB_SHA256  out/n16/$N16_DEB" | sha256sum -c --quiet - || exit 1
  if [ "${NIC:-}" = rtl8139 ] || [ "${NIC:-}" = netkvm ] || [ "${ONLY:-}" = N18 ]; then
    [ -f "out/n16/$N16_IMAGE_DEB" ] || fetch_deb "out/n16/$N16_IMAGE_DEB" "pool/main/l/linux/$N16_IMAGE_DEB"
    echo "$N16_IMAGE_DEB_SHA256  out/n16/$N16_IMAGE_DEB" | sha256sum -c --quiet - || exit 1
  fi
fi
# Hito N17: virtio-win's netkvm.sys for Windows 10 on x86-64, untouched, only for the boots that
# run QEMU's virtio-net with it (kernel/n17.sh, and kernel/n15.sh with NIC=netkvm); the disk carries
# it then (tests_n17.rs checks its SHA-256). It is the same file in the guest tools' MSI (4.9 MB)
# as in the ISO (877 MB), so the MSI is what is fetched; its CAB is read with msitools and
# cabextract in a container of Ubuntu, once.
N17_MSI=virtio-win-gt-x64.msi
N17_MSI_URL=https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/$N17_MSI
N17_MSI_SHA256=4f4388468a7ac5286bd1f1924ef02e7281a60a600390a7cfcfd55809efc0889f
N17_SYS_SHA256=d97f7017244cb73017dabfbd1a9648ecc8dc539da7312a31469a299ad6c39316
if [ "${ONLY:-}" = N17 ] || [ "${ONLY:-}" = N18 ] || [ "${NIC:-}" = netkvm ]; then
  mkdir -p out/n17
  if [ ! -f out/n17/netkvm.sys ]; then
    [ -f "out/n17/$N17_MSI" ] || curl -fsSL --connect-timeout 20 --retry 2 -o "out/n17/$N17_MSI" "$N17_MSI_URL"
    echo "$N17_MSI_SHA256  out/n17/$N17_MSI" | sha256sum -c --quiet - || exit 1
    MSYS_NO_PATHCONV=1 docker run --rm --platform linux/amd64 -v "$HERE/out/n17:/n" ubuntu:24.04 bash -c '
      set -e
      apt-get update -qq > /dev/null
      apt-get install -y -qq msitools cabextract > /dev/null
      cd /tmp
      for s in $(msiinfo streams /n/virtio-win-gt-x64.msi | grep -i cab); do
        msiinfo extract /n/virtio-win-gt-x64.msi "$s" > "$s"
        cabextract -q -F FILE_netkvm_w10_amd64.sys -d c "$s" || true
      done
      cp c/FILE_netkvm_w10_amd64.sys /n/netkvm.sys'
  fi
  echo "$N17_SYS_SHA256  out/n17/netkvm.sys" | sha256sum -c --quiet - || exit 1
fi
# Hito N18: curl.exe for Windows, curl.se's build, untouched: the program of Windows of the
# unification (the same program Windows 10 carries in System32). Its zip, fixed with its SHA-256,
# and the program in it with its own; the disk carries it only for kernel/n18.sh.
N18_CURL_ZIP=curl-8.24.0_1-win64-mingw.zip
N18_CURL_URL=https://curl.se/windows/dl-8.24.0_1/$N18_CURL_ZIP
N18_CURL_ZIP_SHA256=12ebcfb9d525207a0857bebbaa06e7d5864cce0c862ea8b26aaa58ee70698d4a
N18_CURL_SHA256=e89ae4f459552197bef2d1b15f310b4e844a05de01a7eaacb9fc9ceea123c83b
if [ "${ONLY:-}" = N18 ]; then
  mkdir -p out/n18
  if [ ! -f out/n18/curl.exe ]; then
    [ -f "out/n18/$N18_CURL_ZIP" ] || curl -fsSL --connect-timeout 20 --retry 2 -o "out/n18/$N18_CURL_ZIP" "$N18_CURL_URL"
    echo "$N18_CURL_ZIP_SHA256  out/n18/$N18_CURL_ZIP" | sha256sum -c --quiet - || exit 1
    unzip -p "out/n18/$N18_CURL_ZIP" curl-8.24.0_1-win64-mingw/bin/curl.exe > out/n18/curl.exe
  fi
  echo "$N18_CURL_SHA256  out/n18/curl.exe" | sha256sum -c --quiet - || exit 1
fi
# ampliacion.md, H1: aplay of Ubuntu for the Linux side of kernel/h1.sh (snd-hda-intel is in the
# same linux-modules-extra package as virtio_snd).
ALSA_UTILS_DEB=alsa-utils_1.2.9-1ubuntu5_amd64.deb
ALSA_UTILS_DEB_SHA256=964331366e162595a595be0d4789e30fac939688006e0f0f569b53b0f6568716
LIBASOUND_DEB=libasound2t64_1.2.11-1ubuntu0.3_amd64.deb
LIBASOUND_DEB_SHA256=5d17bfb5683eb99f1be951fe48e1be5bf3c52391913b6b74a8aecf9b4f5e779f
LIBASOUND_DATA_DEB=libasound2-data_1.2.11-1ubuntu0.3_all.deb
LIBASOUND_DATA_DEB_SHA256=0c26896193480d9dbb055e85e8ddfb9c9f34cf19afee340987cd6311e2886fc1
if [ "${ONLY:-}" = H1 ]; then
  [ -f "out/sound/$ALSA_UTILS_DEB" ] || fetch_deb "out/sound/$ALSA_UTILS_DEB" "pool/main/a/alsa-utils/$ALSA_UTILS_DEB"
  [ -f "out/sound/$LIBASOUND_DEB" ] || fetch_deb "out/sound/$LIBASOUND_DEB" "pool/main/a/alsa-lib/$LIBASOUND_DEB"
  [ -f "out/sound/$LIBASOUND_DATA_DEB" ] || fetch_deb "out/sound/$LIBASOUND_DATA_DEB" "pool/main/a/alsa-lib/$LIBASOUND_DATA_DEB"
  echo "$ALSA_UTILS_DEB_SHA256  out/sound/$ALSA_UTILS_DEB" | sha256sum -c --quiet -
  echo "$LIBASOUND_DEB_SHA256  out/sound/$LIBASOUND_DEB" | sha256sum -c --quiet -
  echo "$LIBASOUND_DATA_DEB_SHA256  out/sound/$LIBASOUND_DATA_DEB" | sha256sum -c --quiet -
fi
if [ ! -f out/n13/generated.tar ] || [ ! -f out/n13/helix-kiosk ] || [ helix-kiosk/kiosk.c -nt out/n13/helix-kiosk ] \
  || [ n13-debs.txt -nt out/n13/generated.tar ] || [ n13-build.sh -nt out/n13/generated.tar ] \
  || [ -n "$(find apps \( -name '*.txt' -o -name '*.gschema.override' \) -newer out/n13/generated.tar 2> /dev/null)" ] \
  || [ ! -f out/n13/helix-web ] || [ helix-web/web.c -nt out/n13/helix-web ]; then
  MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" ubuntu:24.04 bash /k/n13-build.sh
fi
# ampliacion.md, A3: the test archive of kernel/a3.sh, made once in a container (kernel/a3-archive.sh).
if [ "${ONLY:-}" = A3 ] && { [ ! -f out/a3/hashes.txt ] || [ a3-archive.sh -nt out/a3/hashes.txt ]; }; then
  MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" ubuntu:24.04 bash /k/a3-archive.sh
fi
# The shell, ui/, for the disk: the builder container sees only this folder.
rm -rf out/n13/ui && cp -r ../ui out/n13/ui
[ -f out/wine/busybox.exe ] || curl -fsSL -o out/wine/busybox.exe "https://frippery.org/files/busybox/$BUSYBOX_W32"
echo "$BUSYBOX_W32_SHA256  out/wine/busybox.exe" | sha256sum -c --quiet -
cargo build -q --release -p windows-check --target x86_64-pc-windows-gnu
cp target/x86_64-pc-windows-gnu/release/windows-check.exe out/wine/windows-check.exe
# W2: the same tar has the template of the people's prefixes (/usr/lib/helix/wine-prefix).
if [ ! -f out/wine/prefix.tar ] || [ ../lab/wine/prefix.sh -nt out/wine/prefix.tar ]; then
  LAB=$(cd ../lab/wine && (pwd -W 2> /dev/null || pwd))
  docker build -q -t helix-wine-ref -f ../lab/wine/Dockerfile ../lab/wine > /dev/null
  MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out/wine:/o" -v "$LAB:/l:ro" helix-wine-ref bash /l/prefix.sh
fi
# A run of one hito alone (ONLY=N10): a boot file says so to the kernel.
rm -f out/esp/HELIX/PROGRAMS/only
[ -n "${ONLY:-}" ] && echo "$ONLY" > out/esp/HELIX/PROGRAMS/only
# Each file N6 puts on the disk: its SHA-256, where it is in its package, where it goes.
cat > out/packages/files.txt << 'EOF'
c20a2dc8917c755f02b94049356320fe1f62ac7d9f8994731f807d9df39302da usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2 /lib64/ld-linux-x86-64.so.2
3a15d66867d83762c7f2f1e37359cb8f6c5743edb369c65285cb0b1c4f7498bf usr/lib/x86_64-linux-gnu/libc.so.6 /lib/x86_64-linux-gnu/libc.so.6
0d5c6788b9e87eb2f6672ae7dd1fb1fc9e4d13b930d988f28e4c040ff5b79c19 usr/bin/cat /usr/bin/cat
5c63567e30e1e9c99aabecc1b87a3780b3c134e3854de88c4ed48bedab736bf7 usr/bin/echo /usr/bin/echo
9005273a966c875547a4317288bdd92e7b2aa49ad86bc9978121242106405e6b usr/bin/wc /usr/bin/wc
2f990e7472d0c4dc6826c4afd827c61288d8a7f5e12debe8b116a99eeab7b83e usr/bin/head /usr/bin/head
1382e6983a5e69b202a5941483b5208157eda15aace592c7ee75497cb7123ee1 usr/bin/seq /usr/bin/seq
35ee22fe3bc5387017902f243d19f5d967e74d9f682b10d1c25fe0bce2b03733 usr/bin/tr /usr/bin/tr
fc455c57afe3afb1772c097c6be408725ece261be9182840a490bbe1545992c8 usr/bin/basename /usr/bin/basename
8a63c98320173f79e263115e10cefc170155e47d1fd4b5a70e4429d2699cae28 usr/bin/true /usr/bin/true
8ac215ec4c1ce4a9c23a10cd3e5898d60419bdfab1ac7444d6bdd1690701de24 usr/bin/sleep /usr/bin/sleep
f7bee5c97e510592cc16f088ecfb6a2af84d61ad5821abfb2628b43850e9551e usr/bin/yes /usr/bin/yes
e51fc98d1215569a555c03c991835c234d6f05ded01a23ae99a33b8854270e86 usr/bin/false /usr/bin/false
6866ed711dab8927e1bf82bf1cd30e828bdfc34f3cc1e83b1c9eb01ce6c37d9a usr/lib/x86_64-linux-gnu/libcrypto.so.3 /lib/x86_64-linux-gnu/libcrypto.so.3
0052ad741146f4c344e61a9606b37209df7113ae9d569c620d1640e176d982d3 usr/bin/sort /usr/bin/sort
4d2db56c867e5324e0084c9e897f6360d37517de77ac96f2bd31494223d69a60 usr/bin/sha256sum /usr/bin/sha256sum
c4174132ca23181293f4a60abd92b1b71c148566fef782a2ca3a9eda800f9c98 usr/bin/wev /usr/bin/wev
bebef1213abf4919fda5b126cf89cc5c0faf39f31ab95ceeb7f872868e7550b1 usr/bin/weston-simple-shm /usr/bin/weston-simple-shm
efde3b27ea7b7b7ef3861a8f9b9a79e505001aabd1ebd7c155508a20eb46a105 usr/bin/weston-simple-touch /usr/bin/weston-simple-touch
1c22abb422953442aa12822ea51ac76d1c8be92ed143e0159e0f830776cde2b2 usr/lib/x86_64-linux-gnu/libwayland-client.so.0.22.0 /lib/x86_64-linux-gnu/libwayland-client.so.0
3eb6c7315985803a7c72cb81aa3293b763e6cfc907b70b7b2f641c2827cd90f9 usr/lib/x86_64-linux-gnu/libxkbcommon.so.0.0.0 /lib/x86_64-linux-gnu/libxkbcommon.so.0
00f593fe192f2851b8ce23b25cec2488d769beb5a8f63e8c9e563071e1075153 usr/lib/x86_64-linux-gnu/libffi.so.8.1.4 /lib/x86_64-linux-gnu/libffi.so.8
EOF
docker build -q -t helix-os-builder -f ../os/Dockerfile.builder ../os > /dev/null
# The disk first (hito N11): the kernel carries its seal.
MSYS_NO_PATHCONV=1 docker run --rm -e BUSYBOX_DEB="$BUSYBOX_DEB" -e BUSYBOX_SHA256="$BUSYBOX_SHA256" \
  -e LIBC_DEB="$LIBC_DEB" -e COREUTILS_DEB="$COREUTILS_DEB" -e LIBSSL_DEB="$LIBSSL_DEB" -e IMAGE="${IMAGE:-0}" \
  -e N16_DEB="$N16_DEB" -e ONLY="${ONLY:-}" -e NIC="${NIC:-virtio}" -e HELIX_BROKEN="${HELIX_BROKEN:-}" \
  -v "$HERE/out:/out" -v "$HERE:/k:ro" helix-os-builder bash -c '
  set -o pipefail
  dpkg-deb --fsys-tarfile "/out/busybox/$BUSYBOX_DEB" | tar -xO ./usr/bin/busybox > /out/esp/HELIX/PROGRAMS/busybox
  echo "$BUSYBOX_SHA256  /out/esp/HELIX/PROGRAMS/busybox" | sha256sum -c --quiet - || exit 1
  # Hito N6: the glibc and coreutils out of their packages, each file checked, for the disk.
  rm -rf /tmp/pk && mkdir /tmp/pk
  dpkg-deb -x "/out/packages/$LIBC_DEB" /tmp/pk && dpkg-deb -x "/out/packages/$COREUTILS_DEB" /tmp/pk \
    && dpkg-deb -x "/out/packages/$LIBSSL_DEB" /tmp/pk || exit 1
  # Hito N12: the Wayland programs of Ubuntu and their libraries.
  grep -v "^#" /k/n12-debs.txt | while read -r sha pool; do dpkg-deb -x "/out/packages/$(basename "$pool")" /tmp/pk; done
  files=()
  while read -r sha from to; do
    echo "$sha  /tmp/pk/$from" | sha256sum -c --quiet - || exit 1
    files+=(--file "$to=/tmp/pk/$from")
  done < /out/packages/files.txt
  # Hito N8: linux-check, the same file as on the boot partition, on the disk too.
  files+=(--file /usr/bin/linux-check=/out/esp/HELIX/PROGRAMS/linux-check)
  # docs/nucleo.md, N20: the public keys of the person, for helix-update (only with HELIX_KEYS).
  if [ -f /out/keys/update.pem ]; then
    files+=(--file /etc/helix/keys/update.pem=/out/keys/update.pem --file /etc/helix/keys/db.crt=/out/keys/db.crt)
  fi
  # Hito N9: the BusyBox of N4, the same file, at /usr/bin/busybox, and /bin/sh a link to it; and
  # linux-check-wx, linux-check by another name.
  files+=(--file /usr/bin/busybox=/out/esp/HELIX/PROGRAMS/busybox --link /bin/sh=/usr/bin/busybox)
  files+=(--file /usr/bin/linux-check-wx=/out/esp/HELIX/PROGRAMS/linux-check)
  # Hito N12: the display server, and the steps of the test, the same for Linux.
  files+=(--file /usr/bin/helix-display=/out/helix-display --text /usr/share/helix/n12-steps.sh=/k/n12-steps.sh)
  # ampliacion.md, C1: its steps, and the programs Inicio lists (their .desktop files).
  files+=(--text /usr/share/helix/c1-steps.sh=/k/c1-steps.sh)
  # ampliacion.md, D8: the steps of the USB sticks, the same for Linux.
  files+=(--text /usr/share/helix/d8-steps.sh=/k/d8-steps.sh)
  for f in /k/c1-applications/*.desktop; do files+=(--text "/usr/share/applications/$(basename "$f")=$f"); done
  # ampliacion.md, O1: its steps (its programs are in the desktop s tree, kernel/apps/o1.txt).
  files+=(--text /usr/share/helix/o1-steps.sh=/k/o1-steps.sh)
  # ampliacion.md, X1: its steps, and the programs of X11 for Inicio that Ubuntu gives no .desktop file.
  files+=(--text /usr/share/helix/x1-steps.sh=/k/x1-steps.sh)
  for f in /k/x1-applications/*.desktop; do files+=(--text "/usr/share/applications/$(basename "$f")=$f"); done
  # ampliacion.md, W2: its steps, and the programs of Windows of Inicio (helix-wine and the
  # template of the prefixes are in Wine s tree).
  files+=(--text /usr/share/helix/w2-steps.sh=/k/w2-steps.sh)
  for f in /k/w2-applications/*.desktop; do files+=(--text "/usr/share/applications/$(basename "$f")=$f"); done
  # ampliacion.md, J1: its steps, and the test authority (kernel/j1-pki.sh, once), which nothing of
  # the system trusts: the test person puts it in her own anchors.
  bash /k/j1-pki.sh /out/j1/pki || exit 1
  files+=(--text /usr/share/helix/j1-steps.sh=/k/j1-steps.sh --text /usr/share/helix/j1/ca.pem=/out/j1/pki/ca.pem)
  files+=(--text /usr/share/X11/xkb/README.helix=/k/xkb-note.txt)
  # And the same files, where they go on the disk, for the Linux of kernel/n12.sh.
  rm -rf /out/n12-root && mkdir -p /out/n12-root
  for f in /lib64/ld-linux-x86-64.so.2 /lib/x86_64-linux-gnu/libc.so.6 /usr/bin/wev /usr/bin/weston-simple-shm /usr/bin/weston-simple-touch \
    /lib/x86_64-linux-gnu/libwayland-client.so.0 /lib/x86_64-linux-gnu/libxkbcommon.so.0 /lib/x86_64-linux-gnu/libffi.so.8; do
    from=$(awk -v to="$f" "\$3 == to { print \$2 }" /out/packages/files.txt)
    mkdir -p "/out/n12-root$(dirname "$f")" && cp "/tmp/pk/$from" "/out/n12-root$f" || exit 1
  done
  mkdir -p /out/n12-root/usr/bin /out/n12-root/usr/share/helix
  # Programs, whatever mode their copy on the boot partition has (644 on the Mac, where Docker shows
  # a file as it is; on Windows every file looked executable): without it the init of N12 and N13
  # cannot run BusyBox, and Linux says "No working init found".
  install -m 755 /out/helix-display /out/esp/HELIX/PROGRAMS/linux-check /out/esp/HELIX/PROGRAMS/busybox /out/n12-root/usr/bin/
  cp /k/n12-steps.sh /out/n12-root/usr/share/helix/
  mkdir -p /out/n12-root/usr/share/X11/xkb && cp /k/xkb-note.txt /out/n12-root/usr/share/X11/xkb/README.helix
  # Mejora 9: the service manager, and its services.
  # N14.1 (IMAGE=1): the image a person boots has none of the services of the tests (services-person.txt).
  services=/k/services.txt
  [ "$IMAGE" = 1 ] && services=/k/services-person.txt
  files+=(--file /usr/bin/helix-launch=/out/helix-launch --text /etc/helix/services=$services)
  # N14: the law of the boot a person uses, read by the kernel before the first service (startup.rs).
  files+=(--text /etc/helix/law=/k/law.txt)
  # ampliacion.md, S1: helix-launchctl, and the services of /etc/helix/services.d.
  files+=(--file /usr/bin/helix-launchctl=/out/helix-launchctl)
  # A2 and M1: the API of the system, and its MCP server.
  files+=(--file /usr/bin/helix-api=/out/helix-api --file /usr/bin/helix-mcp=/out/helix-mcp)
  # D4: the sound server, and its player.
  files+=(--file /usr/bin/helix-sound=/out/helix-sound --file /usr/bin/helix-play=/out/helix-play)
  # ampliacion.md, S2: the volume, the clock by the network, the version, and the check of R2 and S2.
  files+=(--file /usr/bin/helix-volume=/out/helix-volume --file /usr/bin/helix-time=/out/helix-time)
  files+=(--text /etc/helix/version=/out/version --text /etc/helix/release=/out/release --text /usr/share/helix/settings-check.py=/k/settings-check.py)
  # K1: the terminal on the screen.
  files+=(--file /usr/bin/helix-term=/out/helix-term)
  # Not a test: the desktop for a person (kernel/desktop.sh, kernel/preview.sh).
  files+=(--text /usr/share/helix/desktop.sh=/k/desktop.sh)
  # ampliacion.md, B1 and L1: the system boot starts the desktop (desktop.d) and helix-session.
  files+=(--file /usr/bin/helix-session=/out/helix-session)
  # Hito N16: linuxkpi, and with ONLY=N16 the driver of Linux it runs, out of its package untouched.
  files+=(--file /usr/lib/helix/linuxkpi=/out/linuxkpi)
  if [ -f "/out/n16/$N16_DEB" ]; then
    dpkg-deb --fsys-tarfile "/out/n16/$N16_DEB" \
      | tar -xO ./lib/modules/6.8.0-155-generic/kernel/drivers/net/ethernet/realtek/8139cp.ko.zst | zstd -dc > /tmp/8139cp.ko || exit 1
    files+=(--file /usr/lib/helix/linux/8139cp.ko=/tmp/8139cp.ko)
    # D2: the same module with one name it asks for changed (jiffies, the clock of Linux: jiffiez),
    # which linuxkpi must refuse to load.
    python3 -c "import sys; d = open(sys.argv[1], \"rb\").read(); assert d.count(b\"\\0jiffies\\0\") == 1; open(sys.argv[2], \"wb\").write(d.replace(b\"\\0jiffies\\0\", b\"\\0jiffiez\\0\"))" /tmp/8139cp.ko /tmp/8139cp-changed.ko || exit 1
    files+=(--file /usr/lib/helix/linux/8139cp-changed.ko=/tmp/8139cp-changed.ko)
  fi
  # Hito N17: ndiskpi, and with ONLY=N17 or NIC=netkvm the driver of Windows it runs, untouched.
  files+=(--file /usr/lib/helix/ndiskpi=/out/ndiskpi)
  if [ -f /out/n17/netkvm.sys ] && { [ "$ONLY" = N17 ] || [ "$ONLY" = N18 ] || [ "$NIC" = netkvm ]; }; then
    files+=(--file /usr/lib/helix/windows/netkvm.sys=/out/n17/netkvm.sys)
    # W2: the same driver with the name of one function it imports changed (NdisMSleep, which
    # NDIS gives: NdisMSleeq), which ndiskpi must refuse to load.
    python3 -c "import sys; d = open(sys.argv[1], \"rb\").read(); assert d.count(b\"NdisMSleep\\0\") == 1; open(sys.argv[2], \"wb\").write(d.replace(b\"NdisMSleep\\0\", b\"NdisMSleeq\\0\"))" /out/n17/netkvm.sys /tmp/netkvm-changed.sys || exit 1
    files+=(--file /usr/lib/helix/windows/netkvm-changed.sys=/tmp/netkvm-changed.sys)
  fi
  # Hito N18: curl.exe and the steps of the unification.
  if [ "$ONLY" = N18 ] && [ -f /out/n18/curl.exe ]; then
    files+=(--file /usr/share/helix/n18/curl.exe=/out/n18/curl.exe --text /usr/share/helix/n18-steps.sh=/k/n18-steps.sh)
  fi
  # ampliacion.md, I1: the installer (its service is in services.d).
  files+=(--file /usr/bin/helix-install=/out/helix-install --link /usr/bin/helix-update=/usr/bin/helix-install)
  # ampliacion.md, A3: helix-get and the system s sources of packages (Ubuntu 24.04, signed).
  files+=(--file /usr/bin/helix-get=/out/helix-get --text /etc/helix/get/sources=/k/helix-get/sources)
  # docs/nucleo.md, N19: HELIX_BROKEN=screen makes a version whose screen service runs a program
  # that is not there: it boots, and its login screen never comes (the version that has to fail).
  for f in /k/desktop.d/*; do
    name=$(basename "$f")
    if [ "$HELIX_BROKEN" = screen ] && [ "$name" = escritorio ]; then
      sed "s|/usr/bin/helix-display\$|/usr/bin/helix-display-not-here|" "$f" > /tmp/escritorio-broken
      f=/tmp/escritorio-broken
    fi
    files+=(--text "/etc/helix/desktop.d/$name=$f")
  done
  for f in /k/services.d/*; do
    [ "$IMAGE" = 1 ] && [ "$(basename "$f")" = pruebas ] && continue
    files+=(--text "/etc/helix/services.d/$(basename "$f")=$f")
  done
  # Mejora 10: the profiles, and caja, linux-check by another name, with one.
  files+=(--file /usr/bin/caja=/out/esp/HELIX/PROGRAMS/linux-check --text /etc/helix/profiles=/k/profiles.txt)
  # Hito N10: Wine and its prefix, and the Windows programs and their folder (kernel/wine-tree.sh).
  bash /k/wine-tree.sh /out /tmp/wine || exit 1
  files+=(--import /tmp/wine)
  # Hito N13: the desktop (kernel/n13-tree.sh), on the disk only: the Linux of the other hitos does
  # not need it. Its Linux (kernel/n13.sh) gets the same tree, with what the desktop uses of the
  # rest: the server and files of N12, BusyBox, linux-check, and the user of the machine.
  bash /k/n13-tree.sh /out /tmp/n13 || exit 1
  files+=(--import-disk /tmp/n13)
  # (Ubuntu keeps /lib and /lib64 as links into /usr: what N12 has there goes through them.)
  rm -rf /out/n13-root && cp -a /tmp/n13 /out/n13-root \
    && tar -C /out/n12-root -cf - . | tar -C /out/n13-root -xf - --keep-directory-symlink \
    && cp /tmp/wine/etc/passwd /tmp/wine/etc/group /out/n13-root/etc/ || exit 1
  # N14.1 (IMAGE=1): the image a person boots has no account with a known password, only the
  # system s own; its first boot makes the first person (N14.2).
  if [ "$IMAGE" = 1 ]; then
    python3 /k/accounts.py --system-only /tmp/wine/etc && cp /tmp/wine/etc/passwd /tmp/wine/etc/group /out/n13-root/etc/ || exit 1
    echo "[kernel] the image: only the system s account"
  fi
  # Hito N15: the tree of the network test (kernel/n15-tree.sh): Python, BusyBox, the steps, what
  # httpd serves and the names, on the disk only, as for N13. Its Linux (kernel/n15.sh) gets the
  # same tree.
  bash /k/n15-tree.sh /out /tmp/n15 || exit 1
  files+=(--import-disk /tmp/n15)
  rm -rf /out/n15-root && cp -a /tmp/n15 /out/n15-root || exit 1
  # Hito N5: the disk, and what the host says of it, with its own tools. The manifest is of every
  # file of the disk, those of the trees of N13 and N15 too (hito N15, R7), from helixfs.py itself.
  # ampliacion.md, V1: /home, empty, where the data volume goes.
  # U1: /etc/shadow is nobody s (user 0), and only it may read it: nobody may.
  # D8: /media, empty and nobody s, where the kernel puts the USB sticks.
  rm -rf /tmp/tree && python3 /k/helixfs.py /out/disk.img "${files[@]}" --folder /home --folder /media --owner /media=0:0:0755 --owner /etc/shadow=0:0:0600 --cpio /out/disk.cpio --tree /tmp/tree \
    --seal /out/disk.seal --manifest /out/esp/HELIX/PROGRAMS/disk.manifest || exit 1
  sha256sum /out/disk.img | cut -d" " -f1 > /out/esp/HELIX/PROGRAMS/disk.sha256
  echo "  [host] disk.manifest: $(wc -l < /out/esp/HELIX/PROGRAMS/disk.manifest) files, SHA-256 $(sha256sum < /out/esp/HELIX/PROGRAMS/disk.manifest | cut -d" " -f1)"
  # Hito N11: the seal as the host reads it back from the image, with --check (its own code):
  # the kernel is built with the one the image was made with (/out/disk.seal).
  python3 /k/helixfs.py --check /out/disk.img | sed -n "s/.*table SHA-256 \([0-9a-f]*\): good/\1/p" \
    > /out/esp/HELIX/PROGRAMS/disk.seal
  [ -s /out/esp/HELIX/PROGRAMS/disk.seal ] || exit 1
'
# The kernel, with the disk's seal, and its loader; and both without a seal, for mejora 7's
# chain, whose disk changes in every boot.
# docs/nucleo.md, N21: and with the SHA-256 of the helix-install the installer copies to the boot
# partition, the only one the rescue runs.
HELIX_RESCUE_SHA256=$(sha256sum < out/helix-install | cut -d" " -f1) \
HELIX_SEAL=$(cat out/disk.seal) HELIX_USER_DIR="$HERE/target/user/x86_64-unknown-none/release" \
  cargo build -q --release -p helix-kernel --target x86_64-unknown-none ${TRACE:+--features trace}
HELIX_KERNEL_ELF="$HERE/target/x86_64-unknown-none/release/helix-kernel" \
  cargo build -q --release -p helix-boot --target x86_64-unknown-uefi
cp target/x86_64-unknown-uefi/release/helix-boot.efi out/esp/EFI/BOOT/BOOTX64.EFI
# ampliacion.md, I1: the medium's own loader, for the installer to copy (/dev/helix/loader); N19: and
# its kernel by itself, for slot A of the disk it installs (/dev/helix/kernel).
cp out/esp/EFI/BOOT/BOOTX64.EFI out/esp/HELIX/PROGRAMS/BOOTX64.EFI
cp target/x86_64-unknown-none/release/helix-kernel out/kernel.elf
cp out/kernel.elf out/esp/HELIX/PROGRAMS/KERNEL
# docs/nucleo.md, N20: the loader and the kernel, signed with the person's db key.
if [ -n "${HELIX_KEYS:-}" ]; then
  bash sign.sh "$HELIX_KEYS" || exit 1
fi
echo "[kernel] kernel $(wc -c < target/x86_64-unknown-none/release/helix-kernel) bytes, loader with it inside $(wc -c < out/esp/EFI/BOOT/BOOTX64.EFI) bytes, with the seal $(cat out/disk.seal)"
HELIX_USER_DIR="$HERE/target/user/x86_64-unknown-none/release" \
  cargo build -q --release -p helix-kernel --target x86_64-unknown-none --target-dir target/unsealed
HELIX_KERNEL_ELF="$HERE/target/unsealed/x86_64-unknown-none/release/helix-kernel" \
  cargo build -q --release -p helix-boot --target x86_64-unknown-uefi --target-dir target/unsealed
mkdir -p out/unsealed
cp target/unsealed/x86_64-unknown-uefi/release/helix-boot.efi out/unsealed/BOOTX64.EFI
# N14.1 (IMAGE=1): the image a person boots, out/helix.img: a GPT with the boot partition (the loader
# with the sealed kernel inside, and system.boot), the sealed disk and an empty data volume, made by
# the installer's own code with nobody on it and a fixed seed (the same bytes every time). Its boot
# partition carries its own loader in \HELIX\PROGRAMS too, as the test medium does: /dev/helix/loader,
# what «Instalar Hélix» copies to the new disk (N14.7).
if [ "${IMAGE:-0}" = 1 ]; then
  rm -f out/helix.img
  MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" helix-os-builder \
    /out/helix-install --image /out/helix.img --size $((2 << 30)) --system-image /out/disk.img \
      --loader /out/esp/EFI/BOOT/BOOTX64.EFI --kernel /out/kernel.elf --release "$(cat out/release)" --no-person --seed 14 \
      --boot-file BOOTX64.EFI=/out/esp/EFI/BOOT/BOOTX64.EFI --boot-file KERNEL=/out/kernel.elf \
      | grep -v "^I1 \(system\|verify\) " || exit 1
  echo "[kernel] the image: out/helix.img, SHA-256 $(sha256sum < out/helix.img | cut -d" " -f1)"
fi

status=0
# The preview (kernel/preview.sh): its page, on this machine only, and a name to stop it by.
PREVIEW=()
[ "${ONLY:-}" = PREVIEW ] && PREVIEW=(--name helix-os-preview -p 127.0.0.1:8080:8080)
MSYS_NO_PATHCONV=1 docker run --rm ${PREVIEW[@]+"${PREVIEW[@]}"} -e RUNS="$RUNS" -e BOOT_TIMEOUT="${BOOT_TIMEOUT:-3600}" -e DISK="${DISK:-virtio}" -e NIC="${NIC:-virtio}" -e ONLY="${ONLY:-}" -e IMAGE="${IMAGE:-0}" -e N13_HELIX_ONLY="${N13_HELIX_ONLY:-0}" -e N13_TIMEOUT="${N13_TIMEOUT:-7200}" -e N15_TIMEOUT="${N15_TIMEOUT:-1800}" -e D5_TIMEOUT="${D5_TIMEOUT:-1800}" -e D7_TIMEOUT="${D7_TIMEOUT:-1800}" -e D6_TIMEOUT="${D6_TIMEOUT:-1800}" -e D8_TIMEOUT="${D8_TIMEOUT:-1800}" -e V1_TIMEOUT="${V1_TIMEOUT:-1800}" -e U1_TIMEOUT="${U1_TIMEOUT:-1800}" -e A1_TIMEOUT="${A1_TIMEOUT:-1800}" -e A3_TIMEOUT="${A3_TIMEOUT:-3600}" -e R1_TIMEOUT="${R1_TIMEOUT:-1800}" -e R2_TIMEOUT="${R2_TIMEOUT:-1800}" -e S2_TIMEOUT="${S2_TIMEOUT:-1800}" -e B1_TIMEOUT="${B1_TIMEOUT:-3600}" -e L1_TIMEOUT="${L1_TIMEOUT:-7200}" -e U2_TIMEOUT="${U2_TIMEOUT:-7200}" -e F1_TIMEOUT="${F1_TIMEOUT:-7200}" -e I1_TIMEOUT="${I1_TIMEOUT:-3600}" -e N147_TIMEOUT="${N147_TIMEOUT:-5400}" -e N16_TIMEOUT="${N16_TIMEOUT:-1800}" -e N16_DEB="$N16_DEB" -e N16_IMAGE_DEB="$N16_IMAGE_DEB" -e N141_FIRST="$N141_FIRST" -e C1_TIMEOUT="${C1_TIMEOUT:-7200}" -e C1_HELIX_ONLY="${C1_HELIX_ONLY:-0}" -e O1_TIMEOUT="${O1_TIMEOUT:-7200}" -e O1_HELIX_ONLY="${O1_HELIX_ONLY:-0}" -e O1_LINUX_ONLY="${O1_LINUX_ONLY:-0}" -e O1_MEMORY="${O1_MEMORY:-2048}" -e X1_TIMEOUT="${X1_TIMEOUT:-7200}" -e X1_HELIX_ONLY="${X1_HELIX_ONLY:-0}" -e PREVIEW_MODE="${PREVIEW_MODE:-system}" -e D5_TRACE="${D5_TRACE:-0}" -e D4_TIMEOUT="${D4_TIMEOUT:-1800}" -e H1_TIMEOUT="${H1_TIMEOUT:-1800}" -e P1_TIMEOUT="${P1_TIMEOUT:-1800}" -e PIECE="${PIECE:-}" -e RUN="${RUN:-}" -e K1_TIMEOUT="${K1_TIMEOUT:-1800}" -e E1_TIMEOUT="${E1_TIMEOUT:-1800}" -e W2_TIMEOUT="${W2_TIMEOUT:-7200}" -e W2_HELIX_ONLY="${W2_HELIX_ONLY:-0}" -e J1_TIMEOUT="${J1_TIMEOUT:-7200}" -e J1_HELIX_ONLY="${J1_HELIX_ONLY:-0}" -e SOUND_DEB="$SOUND_DEB" -e M7_ONLY="$M7_ONLY" -e M8_ONLY="$M8_ONLY" \
  -e Z1_L1="${Z1_L1:-1}" -e WAKES_TIMEOUT="${WAKES_TIMEOUT:-3600}" \
  -v "$HERE/out:/out" -v "$HERE:/k:ro" -v helix-os-work:/work:ro helix-os-builder bash -c '
  set -o pipefail
  pass=0
  [ "$M7_ONLY" = 1 ] || [ "$M8_ONLY" = 1 ] && RUNS=0
  # ampliacion.md, D1: the disk as an NVMe controller instead of virtio-blk (DISK=nvme, for
  # development; the counted boots use virtio-blk).
  disk_device="virtio-blk-pci,drive=disk,disable-legacy=on"
  [ "$DISK" = nvme ] && disk_device="nvme,serial=helix0,drive=disk"
  # D6: on port 2 of the AHCI controller of q35, whose port 0 has the boot partition. QEMU has
  # no read-only IDE disk: with snapshot=on, what is written goes to a file of its own.
  disk_mode=readonly=on
  [ "$DISK" = ahci ] && disk_device="ide-hd,drive=disk,bus=ide.2" && disk_mode=snapshot=on
  for i in $(seq "$RUNS"); do
    cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
    # The boot test ends QEMU itself through isa-debug-exit: 33 is a pass, 35 a fail.
    timeout "$BOOT_TIMEOUT" qemu-system-x86_64 -machine q35 -cpu max -m 1024 -no-reboot \
      -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
      -drive if=pflash,format=raw,file=/tmp/vars.fd \
      -drive format=raw,file=fat:rw:/out/esp \
      -drive if=none,id=disk,format=raw,$disk_mode,file=/out/disk.img \
      -device "$disk_device" \
      -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
      -display none -vga std -serial file:/out/serial-$i.log -monitor none
    code=$?
    grep -a "HELIX-" /out/serial-$i.log | sed "s/\r//; s/^/  /"
    echo "[kernel] boot $i: QEMU exit $code"
    [ "$code" = 33 ] && grep -aq "HELIX-KERNEL: PASS" /out/serial-$i.log && pass=$((pass + 1))
  done
  echo "[kernel] $pass of $RUNS boots passed"
  if [ -n "$ONLY" ]; then
    [ "$ONLY" = N11 ] && bash /k/n11.sh
    [ "$ONLY" = M11 ] && { bash /k/n11.sh; bash /k/m11.sh; }
    [ "$ONLY" = N12 ] && bash /k/n12.sh
    [ "$ONLY" = N13 ] && bash /k/n13.sh
    [ "$ONLY" = N15 ] && bash /k/n15.sh
    [ "$ONLY" = D5 ] && bash /k/d5.sh
    [ "$ONLY" = D7 ] && bash /k/d7.sh
    [ "$ONLY" = D6 ] && bash /k/d6.sh
    [ "$ONLY" = D8 ] && bash /k/d8.sh
    [ "$ONLY" = V1 ] && bash /k/v1.sh
    [ "$ONLY" = U1 ] && bash /k/u1.sh
    [ "$ONLY" = A1 ] && bash /k/a1.sh
    [ "$ONLY" = A3 ] && bash /k/a3.sh
    [ "$ONLY" = R1 ] && bash /k/r1.sh
    [ "$ONLY" = R2 ] && bash /k/r2.sh
    [ "$ONLY" = S2 ] && bash /k/s2.sh
    [ "$ONLY" = B1 ] && bash /k/b1.sh
    [ "$ONLY" = L1 ] && bash /k/l1.sh
    [ "$ONLY" = N14 ] && bash /k/n14.sh
    [ "$ONLY" = N147 ] && bash /k/n147.sh
    [ "$ONLY" = N16 ] && bash /k/n16.sh
    [ "$ONLY" = N17 ] && bash /k/n17.sh
    [ "$ONLY" = N18 ] && bash /k/n18.sh
    [ "$ONLY" = N141 ] && python3 /k/n141.py /out/helix.img --first "/out/$N141_FIRST"
    [ "$ONLY" = U2 ] && bash /k/u2.sh
    [ "$ONLY" = F1 ] && bash /k/f1.sh
    [ "$ONLY" = I1 ] && bash /k/i1.sh
    [ "$ONLY" = C1 ] && bash /k/c1.sh
    [ "$ONLY" = O1 ] && bash /k/o1.sh
    [ "$ONLY" = X1 ] && bash /k/x1.sh
    [ "$ONLY" = W2 ] && bash /k/w2.sh
    [ "$ONLY" = J1 ] && bash /k/j1.sh
    [ "$ONLY" = PREVIEW ] && bash /k/preview.sh
    [ "$ONLY" = WAKES ] && bash /k/wakes.sh
    [ "$ONLY" = D4 ] && bash /k/d4.sh
    [ "$ONLY" = H1 ] && bash /k/h1.sh
    [ "$ONLY" = P1 ] && bash /k/p1.sh
    [ "$ONLY" = BOTH ] && bash /k/both.sh
    [ "$ONLY" = K1 ] && bash /k/k1.sh
    [ "$ONLY" = E1 ] && bash /k/e1.sh
    [ "$ONLY" = M14 ] && bash /k/m14.sh
    [ "$ONLY" = Z1 ] && { bash /k/z1.sh; exit; }
    exit 1
  fi
  # Hito N11: the boots of two disks the host changed.
  n11=0
  [ "$M7_ONLY" = 1 ] || [ "$M8_ONLY" = 1 ] || bash /k/n11.sh || n11=1
  # Mejora 7: the chain of three boots of one written disk.
  m7=0
  [ "$M8_ONLY" = 1 ] || bash /k/m7.sh || m7=1
  [ "$M7_ONLY" = 1 ] && exit $m7
  # Mejora 8: the chain of three boots of one disk with snapshots.
  bash /k/m8.sh
  m8=$?
  [ "$M8_ONLY" = 1 ] && exit $m8
  # Mejora 11: the boot of a disk that is written, for C3.
  bash /k/m11.sh
  m11=$?
  # Hito N12: the boot of the screen, the keyboard and the mouse, and the same on Linux.
  bash /k/n12.sh
  n12=$?
  # Hito N13: the boot of the desktop, and the same on Linux.
  bash /k/n13.sh
  n13=$?
  # Hito N15: the boot of the network, and the same programs on Linux, on the same network.
  bash /k/n15.sh
  n15=$?
  # Linux gets an ext4 disk of its own, in the container as the written disk of mejora 7 is.
  rm -f /tmp/keep-ext4.img && truncate -s 64M /tmp/keep-ext4.img && mkfs.ext4 -q -F /tmp/keep-ext4.img
  bash /k/linux-bench/boot.sh /out/linux-bench /out /out/esp/HELIX/PROGRAMS/busybox /out/esp/HELIX/PROGRAMS/linux-check \
    /out/disk.img /out/disk.cpio /tmp/keep-ext4.img
  # Every line that starts with $1 ($2 of them, criterion $3): the same on Linux and in every
  # boot of Hélix, byte for byte.
  same_as_linux() {
    grep -a "^$1 " /out/linux.log | tr -d "\r" > /tmp/linux-lines
    local same=0
    for i in $(seq "$RUNS"); do
      grep -a "^$1 " /out/serial-$i.log | tr -d "\r" > /tmp/helix-lines
      if [ "$(wc -l < /tmp/linux-lines)" = "$2" ] && diff /tmp/linux-lines /tmp/helix-lines > /tmp/diff; then
        same=$((same + 1))
      else
        echo "[kernel] boot $i: the $1 lines differ from Linux:"
        sed "s/^/  /" /tmp/diff
      fi
    done
    echo "[kernel] $3: the $2 cases identical to Linux in $same of $RUNS boots ($(wc -l < /tmp/linux-lines) lines from Linux)"
    [ "$same" = "$RUNS" ]
  }
  same_as_linux HELIX-CASE 17 N4.1/N4.2; n4=$?
  same_as_linux HELIX-DISK 10 N5.3; n5=$?
  same_as_linux HELIX-DYN 12 N6.2; n6=$?
  same_as_linux HELIX-SH 12 N7.2; n7=$?
  same_as_linux HELIX-MT 5 N8.2; n8=$?
  same_as_linux HELIX-FILES 12 N9.1; n9=$?
  same_as_linux HELIX-WIN 12 N10.1; n10=$?
  # Hito N10.1: the Windows lines, the same as Windows 10 too.
  same=0
  for i in $(seq "$RUNS"); do
    grep -a "^HELIX-WIN " /out/serial-$i.log | tr -d "\r" > /tmp/helix-lines
    if diff /k/windows10.txt /tmp/helix-lines > /tmp/diff; then
      same=$((same + 1))
    else
      echo "[kernel] boot $i: the HELIX-WIN lines differ from Windows 10:"
      sed "s/^/  /" /tmp/diff
    fi
  done
  echo "[kernel] N10.1: the 12 cases identical to Windows 10 in $same of $RUNS boots"
  [ "$same" = "$RUNS" ] || n10=1
  [ "$pass" = "$RUNS" ] && [ "$n4" = 0 ] && [ "$n5" = 0 ] && [ "$n6" = 0 ] && [ "$n7" = 0 ] && [ "$n8" = 0 ] && [ "$n9" = 0 ] && [ "$n10" = 0 ] \
    && [ "$n11" = 0 ] && [ "$m7" = 0 ] && [ "$m8" = 0 ] && [ "$m11" = 0 ] && [ "$n12" = 0 ] && [ "$n13" = 0 ] && [ "$n15" = 0 ]' || status=$?

# N1.6: everything that runs in ring 0 is in this folder, and none of it comes from outside.
echo "[kernel] lines of Rust: kernel $(cat helix-kernel/src/*.rs | wc -l) (its boot tests $(cat helix-kernel/src/tests*.rs | wc -l)), boot info $(cat helix-bootinfo/src/*.rs | wc -l), loader $(cat helix-boot/src/*.rs | wc -l), user programs $(cat helix-user/src/*.rs helix-user/src/bin/*.rs helix-user/src/bin/fs/*.rs | wc -l) (the disk's driver $(wc -l < helix-user/src/bin/virtio-blk.rs), its file server $(cat helix-user/src/bin/fs.rs helix-user/src/bin/fs/*.rs | wc -l)), shared protocols $(cat fs-protocol.rs block-protocol.rs | wc -l)"
echo "[kernel] packages in the build: $(grep -c '^name = ' Cargo.lock) ($(grep '^name = ' Cargo.lock | cut -d'"' -f2 | tr '\n' ' '))"
exit $status
