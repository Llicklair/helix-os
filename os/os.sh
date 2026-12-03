#!/usr/bin/env bash
# Host side of Hélix Live (docs/sistema.md): builds helix for Linux and helix-sensor and
# helix-enforcer, then, in a privileged builder container, the disk image and its boot
# test in QEMU. The base system is cached in the Docker volume helix-os-work, so later
# builds skip debootstrap. Results land in os/out/.
#
#   bash os/os.sh             build, then boot it: learn, then watch (hitos A, C, D, G, H, I),
#                             then update it, and go back by itself from a bad update (hito J);
#                             all with Secure Boot and the person's keys, and what they did not
#                             sign refused (hito K); the root verified, and bytes of a slot
#                             changed from outside not used (hito L); a broken slot giving way,
#                             and the rescue entry (hito M)
#   INSTALL=1 bash os/os.sh   also install it onto a second disk and boot that (hitos B, K and L)
#   BOOT_ONLY=1 bash os/os.sh boot-test the last image again
#   UPDATE_AGAIN=1 bash os/os.sh  the update test again, on the disk as the first boots left it
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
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
# After the first boots, every test runs even if one before it failed; the last three judge K, L
# and M from what they all left.
STEPS='bash /src/os/build.sh && bash /src/os/firstboot-test.sh /work/helix-live.img /out &&
  cp --sparse=always /work/helix-live.img /work/after-firstboot.img && { ok=0;
  bash /src/os/update-test.sh /work/helix-live.img /out || ok=1;'
[ -n "${INSTALL:-}" ] && STEPS="$STEPS
  bash /src/os/install-test.sh /work/helix-live.img /out || ok=1;"
STEPS="$STEPS
  bash /src/os/secure-test.sh /out || ok=1;
  bash /src/os/verity-test.sh /out || ok=1;
  bash /src/os/rescue-test.sh /out || ok=1; exit \$ok; }"
[ -n "${BOOT_ONLY:-}" ] && STEPS='bash /src/os/boot-test.sh /work/helix-live.img /out/again'
[ -n "${UPDATE_AGAIN:-}" ] && STEPS='cp --sparse=always /work/after-firstboot.img /work/helix-live.img &&
  bash /src/os/update-test.sh /work/helix-live.img /out'
# K6 searches the repository's history too: its objects, read-only.
GIT_DIR_HOST=$(git rev-parse --path-format=absolute --git-common-dir)
MSYS_NO_PATHCONV=1 docker run --rm --privileged \
  -v "$ROOT:/src:ro" -v helix-os-work:/work -v "$ROOT/os/out:/out" -v "$GIT_DIR_HOST:/git:ro" \
  -e MIRROR -e STATE helix-os-builder bash -c "$STEPS"
