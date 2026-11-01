#!/usr/bin/env bash
# Host side of Hélix Live (docs/sistema.md): builds helix for Linux and helix-sensor and
# helix-enforcer, then, in a privileged builder container, the disk image and its boot
# test in QEMU. The base system is cached in the Docker volume helix-os-work, so later
# builds skip debootstrap. Results land in os/out/.
#
#   bash os/os.sh             build, then boot it twice: learn, then watch (hitos A and C)
#   INSTALL=1 bash os/os.sh   also install it onto a second disk and boot that (hito B)
#   BOOT_ONLY=1 bash os/os.sh boot-test the last image again
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$(pwd -W 2> /dev/null || pwd)

if [ -z "${BOOT_ONLY:-}" ]; then
  cargo build --release -p helix --target x86_64-unknown-linux-musl
  docker build -q -t helix-lab-base -f lab/Dockerfile.base lab > /dev/null
  MSYS_NO_PATHCONV=1 docker run --rm -v "$ROOT:/src" -w /src helix-lab-base \
    sh -c 'make -s -C sensor OUT=/src/target/sensor && make -s -C enforcer OUT=/src/target/enforcer'
fi
docker build -q -t helix-os-builder -f os/Dockerfile.builder os > /dev/null
mkdir -p os/out
STEPS='bash /src/os/build.sh && bash /src/os/firstboot-test.sh /work/helix-live.img /out'
[ -n "${BOOT_ONLY:-}" ] && STEPS='bash /src/os/boot-test.sh /work/helix-live.img /out/again'
[ -n "${INSTALL:-}" ] && STEPS="$STEPS && bash /src/os/install-test.sh /work/helix-live.img /out"
MSYS_NO_PATHCONV=1 docker run --rm --privileged \
  -v "$ROOT:/src:ro" -v helix-os-work:/work -v "$ROOT/os/out:/out" \
  -e MIRROR -e STATE helix-os-builder bash -c "$STEPS"
