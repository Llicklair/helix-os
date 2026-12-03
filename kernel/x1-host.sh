#!/usr/bin/env bash
# ampliacion.md, X1, on the host: helix-display as the window manager of Ubuntu's Xwayland, with
# xterm, xeyes and xev (each with its own X server, `helix-display x11`) and ui/serve.py, in a
# container, without QEMU. The screen is a file (HELIX_DISPLAY_FB_FILE) and the mouse and keyboard
# a FIFO (HELIX_DISPLAY_INPUT); kernel/x1-host.py drives them and reads the pixels back. The unit
# tests of helix-display (x11proto.rs among them) run first: built for Linux here, run there.
#   bash kernel/x1-host.sh            (from the repository; Docker)
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
IMAGE=helix-x1-host
if ! docker image inspect "$IMAGE" > /dev/null 2>&1; then
  docker build -t "$IMAGE" - << 'EOF'
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    xwayland xterm x11-apps x11-utils python3 \
 && rm -rf /var/lib/apt/lists/*
EOF
fi
cargo build -q --release -p helix-display --target x86_64-unknown-linux-musl
mkdir -p out/x1-host
# Docker Desktop may serve a hard link of cargo's half written: a copy (AGENTS.md).
cp target/x86_64-unknown-linux-musl/release/helix-display out/x1-host/helix-display
tests=$(cargo test -q -p helix-display --target x86_64-unknown-linux-musl --no-run --message-format=json 2> /dev/null \
  | grep -o '"executable":"[^"]*helix_display[^"]*"' | tail -1 | sed 's/"executable":"//; s/"$//; s/\\\\/\//g')
cp "$tests" out/x1-host/unit-tests
OUT=$(cd out/x1-host && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
UI=$(cd ../ui && (pwd -W 2> /dev/null || pwd))
MSYS_NO_PATHCONV=1 docker run --rm -v "$OUT:/out" -v "$K:/k:ro" -v "$UI:/ui:ro" "$IMAGE" \
  sh -c '/out/unit-tests -q && python3 -u /k/x1-host.py /out/helix-display /ui /k/x1-applications /out'
