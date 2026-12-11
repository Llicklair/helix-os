#!/usr/bin/env bash
# docs/nucleo.md, N21: every boot counts, and the rescue, from the host. The versions and the test
# keys are N20's (kernel/n20-host.sh with N20_BUILD_ONLY=1 and N20_REUSE=1: built only if they are not
# in out/n20 already); then kernel/n21.sh in the builder container.
#   bash kernel/n21-host.sh
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE" || exit 1
export DOCKER_DEFAULT_PLATFORM=${DOCKER_DEFAULT_PLATFORM:-linux/amd64}
KEYS=${N20_KEYS:-$HOME/.helix-n20-keys}
N20_BUILD_ONLY=1 N20_REUSE=1 N20_KEYS=$KEYS bash n20-host.sh || exit 1
MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$HERE:/k:ro" -v "$KEYS:/keys:ro" helix-os-builder bash /k/n21.sh
