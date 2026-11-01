#!/usr/bin/env bash
# Host side of the lab: builds helix for Linux and runs lab/run.sh in a privileged
# container (eBPF and cgroup v2 need it). Results land in lab/out/<name>/.
#
#   bash lab/lab.sh <name>                     full run (~13 min)
#   LEARN_SECS=60 QUIET_SECS=60 bash lab/lab.sh smoke
set -euo pipefail
cd "$(dirname "$0")/.."
NAME=${1:-run-$(date +%Y%m%d-%H%M%S)}

cargo build --release -p helix --target x86_64-unknown-linux-musl
docker build -q -t helix-lab-base -f lab/Dockerfile.base lab > /dev/null

ROOT=$(pwd -W 2> /dev/null || pwd)   # Windows path under Git Bash, plain path elsewhere
mkdir -p lab/out
MSYS_NO_PATHCONV=1 docker run --rm --privileged --cgroupns=private \
  -v "$ROOT/lab:/lab" \
  -v "$ROOT/target/x86_64-unknown-linux-musl/release/helix:/usr/local/bin/helix:ro" \
  -e LEARN_SECS -e QUIET_SECS -e RATE -e ATTACK_SECS -e LEARN_ARGS \
  helix-lab-base bash /lab/run.sh "$NAME"
