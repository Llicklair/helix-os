#!/usr/bin/env bash
# ampliacion.md, J1, on the host: helix-web, built as kernel/n13-build.sh builds it, on
# helix-display, against kernel/j1.py's HTTPS servers, in a container of Ubuntu with WebKitGTK
# (the image of C1's desktop, helix-c1-desktop), without QEMU (kernel/j1-host.py). Twice: in a
# container with a network (the pages, the links, the download, the two bad certificates), and in
# one without (no default route: «Sin conexión»). The screenshots and logs go to out/j1-host/.
#   bash kernel/j1-host.sh            (from the repository; Docker)
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
IMAGE=helix-c1-desktop
docker image inspect "$IMAGE" > /dev/null 2>&1 || { echo "[j1] no $IMAGE image: bash kernel/c1-host.sh and C1's desktop make it"; exit 1; }
cargo build -q --release -p helix-display --target x86_64-unknown-linux-musl
mkdir -p out/j1-host
# Docker Desktop may serve a hard link of cargo's half written: a copy (AGENTS.md).
cp target/x86_64-unknown-linux-musl/release/helix-display out/j1-host/helix-display
[ -s out/j1/pki/expired.pem ] || MSYS_NO_PATHCONV=1 docker run --rm -v "$(cd out && (pwd -W 2> /dev/null || pwd)):/out" \
  -v "$(pwd -W 2> /dev/null || pwd):/k:ro" helix-os-builder bash /k/j1-pki.sh /out/j1/pki
OUT=$(cd out && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
status=0
for mode in online offline; do
  net=()
  [ "$mode" = offline ] && net=(--network none)
  MSYS_NO_PATHCONV=1 docker run --rm ${net[@]+"${net[@]}"} -v "$OUT:/out" -v "$K:/k:ro" "$IMAGE" sh -c "
    gcc -O2 -Wall -Wextra -Werror -o /tmp/helix-web /k/helix-web/web.c \$(pkg-config --cflags --libs webkit2gtk-4.1 gtk+-3.0) &&
    python3 -u /k/j1-host.py /out/j1-host/helix-display /tmp/helix-web /out/j1/pki /out/j1-host/$mode $mode" || status=1
done
exit $status
