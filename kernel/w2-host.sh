#!/usr/bin/env bash
# ampliacion.md, W2, on the host: Ubuntu's Wine 9.0 with its Wayland driver on helix-display, in a
# container, without QEMU: the two programs of Inicio (kernel/w2-applications) opened by ui/serve.py
# through helix-wine (kernel/helix-wine.sh) and the prefix template of the disk (lab/wine/prefix.sh,
# kept in kernel/out/wine/prefix.tar), the input by helix-display's FIFO and the screen read back
# from its file (kernel/w2-host.py). helix-display's unit tests (ctl.rs's listen too) run first.
#   bash kernel/w2-host.sh                 (from the repository; Docker)
#   STRACE=1 bash kernel/w2-host.sh        the same, serve.py and all it starts under strace -f,
#                                          to kernel/out/w2-host/trace.txt (lab/wine/w2.sh reads it)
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
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
IMAGE=helix-w2-ref
docker build -q -t "$IMAGE" -f ../lab/wine/Dockerfile ../lab/wine > /dev/null
mkdir -p out/w2-host out/wine out/busybox
LAB=$(cd ../lab/wine && (pwd -W 2> /dev/null || pwd))
if [ ! -f out/wine/prefix.tar ] || [ ../lab/wine/prefix.sh -nt out/wine/prefix.tar ]; then
  MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W 2> /dev/null || pwd)/out/wine:/o" -v "$LAB:/l:ro" "$IMAGE" bash /l/prefix.sh
fi
cargo build -q --release -p helix-display --target x86_64-unknown-linux-musl
cargo build -q --release -p windows-check --target x86_64-pc-windows-gnu
# Docker Desktop may serve a hard link of cargo's half written: copies (AGENTS.md).
cp target/x86_64-unknown-linux-musl/release/helix-display out/w2-host/helix-display
cp target/x86_64-pc-windows-gnu/release/windows-check.exe out/w2-host/windows-check.exe
tests=$(cargo test -q -p helix-display --target x86_64-unknown-linux-musl --no-run --message-format=json 2> /dev/null \
  | grep -o '"executable":"[^"]*helix_display[^"]*"' | tail -1 | sed 's/"executable":"//; s/"$//; s/\\\\/\//g')
cp "$tests" out/w2-host/unit-tests
# BusyBox of Ubuntu, as on the disk (hito N4), for helix-wine.
BUSYBOX_DEB=busybox-static_1.36.1-6ubuntu3.1_amd64.deb
[ -f "out/busybox/$BUSYBOX_DEB" ] || fetch_deb "out/busybox/$BUSYBOX_DEB" "pool/main/b/busybox/$BUSYBOX_DEB"
OUT=$(cd out && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
UI=$(cd ../ui && (pwd -W 2> /dev/null || pwd))
STRACE_ARG=""
# (In the container's own /tmp: written line by line into the folder Windows shares, it is far slower.)
[ "${STRACE:-0}" = 1 ] && STRACE_ARG="--strace /tmp/trace.txt"
MSYS_NO_PATHCONV=1 docker run --rm -e STRACE_ARG="$STRACE_ARG" -v "$OUT:/o" -v "$K:/k:ro" -v "$UI:/ui:ro" "$IMAGE" bash -c '
  set -e
  /o/w2-host/unit-tests -q
  dpkg-deb --fsys-tarfile /o/busybox/busybox-static_1.36.1-6ubuntu3.1_amd64.deb | tar -xO ./usr/bin/busybox > /usr/bin/busybox
  chmod 755 /usr/bin/busybox
  usermod -l helix -d /wine ubuntu && mkdir -p /wine && chown 1000:1000 /wine
  tar -C / -xf /o/wine/prefix.tar
  install -m 0755 /k/helix-wine.sh /usr/bin/helix-wine
  mkdir -p /w /apps && cp /o/w2-host/windows-check.exe /w/ && cp /k/w2-applications/*.desktop /apps/
  ln -s /o /out
  code=0
  python3 -u /k/w2-host.py /o/w2-host/helix-display /ui /apps $STRACE_ARG || code=$?
  [ -f /tmp/trace.txt ] && cp /tmp/trace.txt /o/w2-host/trace.txt
  exit $code
'
