#!/usr/bin/env bash
# ampliacion.md, O1, on the host: helix-display with GNOME's calculator and text editor (GTK 4 and
# libadwaita), the person's session bus (Ubuntu's dbus-daemon) and a GTK 3 window, in a container
# of Ubuntu 24.04, without QEMU. The screen is a file (HELIX_DISPLAY_FB_FILE) and the keyboard and
# mouse a FIFO (HELIX_DISPLAY_INPUT), as in kernel/c1-host.sh; kernel/o1-host.py drives them: the
# calculator, saving in the editor, copying and pasting between the three, and nothing going to
# the network. helix-display's unit tests (data.rs's too) run first: built for Linux here, run in
# the container.
#   bash kernel/o1-host.sh            (from the repository; Docker)
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
IMAGE=helix-o1-host
# The image's own list: what O1's programs are, plus strace (to see what goes out), a GTK 3
# window (python3-gi) and glib-compile-schemas (for the override). Rebuilt when this list changes.
PACKAGES="gnome-text-editor gnome-calculator dbus-daemon dbus-bin librsvg2-common python3 python3-gi gir1.2-gtk-3.0 fonts-dejavu-core strace libglib2.0-bin"
if [ "$(docker image inspect -f '{{index .Config.Labels "packages"}}' "$IMAGE" 2> /dev/null)" != "$PACKAGES" ]; then
  docker build -t "$IMAGE" --label "packages=$PACKAGES" - << EOF
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends $PACKAGES && rm -rf /var/lib/apt/lists/*
EOF
fi
cargo build -q --release -p helix-display -p helix-session --target x86_64-unknown-linux-musl
mkdir -p out/o1-host
# Docker Desktop may serve a hard link of cargo's half written: a copy (AGENTS.md).
cp target/x86_64-unknown-linux-musl/release/helix-display out/o1-host/helix-display
cp target/x86_64-unknown-linux-musl/release/helix-session out/o1-host/helix-session
tests=$(cargo test -q -p helix-display --target x86_64-unknown-linux-musl --no-run --message-format=json 2> /dev/null \
  | grep -o '"executable":"[^"]*helix_display[^"]*"' | tail -1 | sed 's/"executable":"//; s/"$//; s/\\\\/\//g')
cp "$tests" out/o1-host/unit-tests
OUT=$(cd out/o1-host && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
# The schemas with O1's override, as root (as n13-build.sh makes them for the disk); then the
# programs as a person, the image's ubuntu (1000), whose bus is in /tmp/run-1000.
MSYS_NO_PATHCONV=1 docker run --rm --cap-add SYS_PTRACE -v "$OUT:/out" -v "$K:/k:ro" "$IMAGE" \
  sh -c '/out/unit-tests -q && python3 /k/o1-host.py schemas /k/apps && chmod -R a+rwX /out \
    && su ubuntu -s /bin/sh -c "python3 -u /k/o1-host.py /out/helix-display /out/helix-session /out"'
