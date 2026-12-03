#!/usr/bin/env bash
# ampliacion.md, Z1.1 (the desktop at rest), on the host: helix-display (its screen a file),
# ui/serve.py and helix-kiosk with Hélix's rules for WebKit, in an Ubuntu 24.04 container at
# native speed, without QEMU. kernel/z1-host.py loads the desktop, leaves it alone and reads the
# CPU time of the web process and the kiosk from /proc/<pid>/stat; then it types in the quick
# note and reads it again. The container gets one CPU, as the emulated machine has.
#   bash kernel/z1-host.sh                   (from the repository; Docker)
#   bash kernel/z1-host.sh desktop still     the named variants of z1-host.py (to see what costs)
#   Z1_BEFORE=kernel/out/z1-before/ui bash kernel/z1-host.sh before desktop before desktop
#       the page before a change and after it, in turns; that ui/ folder made with
#       mkdir -p kernel/out/z1-before && git archive <commit> ui | tar -x -C kernel/out/z1-before
#   Z1_CPU=5 Z1_IDLE=60 bash kernel/z1-host.sh
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
# Z1_BEFORE: another ui/ folder (the one before a change), for the variants "before" and "calm-before".
BEFORE=()
[ -n "${Z1_BEFORE:-}" ] && BEFORE=(-v "$(cd "$Z1_BEFORE" && (pwd -W 2> /dev/null || pwd)):/before:ro")
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
IMAGE=helix-c1-desktop
if ! docker image inspect "$IMAGE" > /dev/null 2>&1; then
  docker build -t "$IMAGE" - << 'EOF'
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    weston wev python3 gcc libc6-dev pkg-config libwebkit2gtk-4.1-dev fonts-dejavu-core adwaita-icon-theme \
    shared-mime-info busybox \
 && rm -rf /var/lib/apt/lists/*
EOF
fi
cargo build -q --release -p helix-display --target x86_64-unknown-linux-musl
mkdir -p out/z1-host
# Docker Desktop may serve a hard link of cargo's half written: a copy (AGENTS.md).
cp target/x86_64-unknown-linux-musl/release/helix-display out/z1-host/helix-display
OUT=$(cd out/z1-host && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
UI=$(cd ../ui && (pwd -W 2> /dev/null || pwd))
MSYS_NO_PATHCONV=1 docker run --rm --cpuset-cpus="${Z1_CPU:-3}" -e Z1_IDLE="${Z1_IDLE:-60}" -e Z1_REPEAT="${Z1_REPEAT:-1}" \
  -v "$OUT:/out" -v "$K:/k:ro" -v "$UI:/ui:ro" ${BEFORE[@]+"${BEFORE[@]}"} "$IMAGE" \
  python3 -u /k/z1-host.py /out/helix-display /ui /out "$@"
