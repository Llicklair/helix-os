#!/usr/bin/env bash
# docs/nucleo.md, N19: updating without fear, from the host. Builds the three versions with
# kernel/run.sh (HELIX_RELEASE=1, 2 and 3; version 3 with HELIX_BROKEN=screen), each its sealed
# disk, its kernel with that seal and its loader, kept in out/n19/vN; then runs kernel/n19.sh in
# the builder container: the installed disk, the update disks, and the boots.
#   bash kernel/n19-host.sh            (N19_REUSE=1: the versions already in out/n19 are not built again)
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE" || exit 1
export DOCKER_DEFAULT_PLATFORM=${DOCKER_DEFAULT_PLATFORM:-linux/amd64}
V=out/n19
mkdir -p "$V"
# Version 1 last: out/ is left as it, the version the installed disk starts with.
for v in 3 2 1; do
  if [ -n "${N19_REUSE:-}" ] && [ -f "$V/v$v/disk.img" ] && [ -f "$V/v$v/kernel.elf" ]; then
    continue
  fi
  broken=
  [ "$v" = 3 ] && broken=screen
  echo "[n19] building version $v${broken:+, its screen broken}"
  # ONLY with no boot of its own: run.sh builds everything and ends (with 1, as every ONLY). The
  # system a person installs (IMAGE=1: the sealed disk with the system's accounts only and no test
  # service, N14.1), not the test disk, whose accounts (helix, ana) the login screen would offer.
  IMAGE=1 HELIX_RELEASE=$v HELIX_BROKEN=$broken ONLY=N19BUILD RUNS=0 bash run.sh > "$V/build-$v.log" 2>&1
  grep -q "^\[kernel\] kernel .* with the seal" "$V/build-$v.log" || {
    echo "[n19] version $v did not build: $V/build-$v.log"
    exit 1
  }
  mkdir -p "$V/v$v"
  cp out/disk.img out/kernel.elf out/esp/EFI/BOOT/BOOTX64.EFI "$V/v$v/" || exit 1
  echo "[n19] version $v: seal $(cat out/disk.seal)"
done
MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" helix-os-builder bash /k/n19.sh
