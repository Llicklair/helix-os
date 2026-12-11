#!/usr/bin/env bash
# docs/nucleo.md, N20: verified boot with the person's keys, from the host.
# - The keys: test keys made by os/keys.sh (in the builder container: openssl and virt-fw-vars) in a
#   folder outside the repository, N20_KEYS (~/.helix-n20-keys). They are no one's, and never the
#   person's: the person's are made the same way, by them, on their machine.
# - Versions 2 and 1 built with them (kernel/run.sh with HELIX_KEYS: the public halves on the sealed
#   disk, the loader and the kernel signed by kernel/sign.sh), kept in out/n20/vN.
# - kernel/n20.sh in the builder container: the firmware, the installed disk and the boots.
# - N20.6 for the repository: no private key's bytes in any file git keeps.
#   bash kernel/n20-host.sh        (N20_REUSE=1: versions already in out/n20 are not built again;
#                                   N20_BUILD_ONLY=1: only the keys and the versions, for kernel/n21-host.sh)
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE" || exit 1
export DOCKER_DEFAULT_PLATFORM=${DOCKER_DEFAULT_PLATFORM:-linux/amd64}
KEYS=${N20_KEYS:-$HOME/.helix-n20-keys}
case "$KEYS/" in
  "$(cd "$HERE/.." && pwd)"/*) echo "[n20] $KEYS is inside the repository: the keys live outside it"; exit 1 ;;
esac
mkdir -p "$KEYS"
MSYS_NO_PATHCONV=1 docker run --rm -v "$KEYS:/keys" -v "$HERE/../os:/os:ro" helix-os-builder bash /os/keys.sh /keys || exit 1
V=out/n20
mkdir -p "$V"
# Version 1 last: out/ is left as it, and out/helix-install is the one its kernel takes for the rescue.
for v in 2 1; do
  if [ -n "${N20_REUSE:-}" ] && [ -f "$V/v$v/disk.img" ] && [ -f "$V/v$v/kernel.elf" ] && [ -f "$V/v$v/BOOTX64.EFI" ] && [ -f "$V/v$v/helix-install" ]; then
    continue
  fi
  echo "[n20] building version $v with the test keys"
  IMAGE=1 HELIX_KEYS=$KEYS HELIX_RELEASE=$v ONLY=N19BUILD RUNS=0 bash run.sh > "$V/build-$v.log" 2>&1
  grep -q "^\[kernel\] kernel .* with the seal" "$V/build-$v.log" && grep -q "^\[sign\] the loader and the kernel" "$V/build-$v.log" || {
    echo "[n20] version $v did not build, or was not signed: $V/build-$v.log"
    exit 1
  }
  mkdir -p "$V/v$v"
  # And its helix-install: the one its kernel runs as the rescue (HELIX_RESCUE_SHA256), which the
  # installer copies to the boot partition.
  cp out/disk.img out/kernel.elf out/esp/EFI/BOOT/BOOTX64.EFI out/helix-install "$V/v$v/" || exit 1
  echo "[n20] version $v: seal $(cat out/disk.seal)"
done
[ -n "${N20_BUILD_ONLY:-}" ] && exit 0
fail=0
MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" -v "$KEYS:/keys:ro" helix-os-builder bash /k/n20.sh || fail=1
python3 n20-keys.py "$KEYS" --repository "$HERE/.." || fail=1
exit $fail
