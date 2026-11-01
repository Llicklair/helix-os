#!/usr/bin/env bash
# Host side of the lab: builds helix for Linux (and helix-sensor and helix-enforcer, on
# Linux) and runs lab/run.sh, or LAB_SCRIPT, in a privileged container (eBPF and
# cgroup v2 need it). Results land in lab/out/<name>/.
#
#   bash lab/lab.sh <name>                     full run (~14 min)
#   LEARN_SECS=60 QUIET_SECS=60 bash lab/lab.sh smoke
#   ENFORCE=0 bash lab/lab.sh reactive         the law only reacts (no BPF LSM)
#   SENSOR=bpftrace bash lab/lab.sh old        the bpftrace sensor instead of helix-sensor
#   WIDE=1 LEARN_SECS=1800 QUIET_SECS=3600 bash lab/lab.sh gate-1b-wide   gate 1b' (~95 min)
#   LAB_SCRIPT=sensor-selftest.sh bash lab/lab.sh selftest   (or sensor-bench.sh)
set -euo pipefail
cd "$(dirname "$0")/.."
NAME=${1:-run-$(date +%Y%m%d-%H%M%S)}

cargo build --release -p helix --target x86_64-unknown-linux-musl
docker build -q -t helix-lab-base -f lab/Dockerfile.base lab > /dev/null

ROOT=$(pwd -W 2> /dev/null || pwd)   # Windows path under Git Bash, plain path elsewhere
# helix-sensor and helix-enforcer (BPF) are built on Linux, against the running kernel's BTF.
MSYS_NO_PATHCONV=1 docker run --rm -v "$ROOT:/src" -w /src helix-lab-base \
  sh -c 'make -s -C sensor OUT=/src/target/sensor && make -s -C enforcer OUT=/src/target/enforcer'
mkdir -p lab/out
MSYS_NO_PATHCONV=1 docker run --rm --privileged --cgroupns=private \
  -v "$ROOT/lab:/lab" \
  -v "$ROOT/target/x86_64-unknown-linux-musl/release/helix:/usr/local/bin/helix:ro" \
  -v "$ROOT/target/enforcer/helix-enforcer:/usr/local/bin/helix-enforcer:ro" \
  -v "$ROOT/target/sensor/helix-sensor:/usr/local/bin/helix-sensor:ro" \
  -v "$ROOT/crates/helix/src/sensor.bt:/usr/local/share/helix/sensor.bt:ro" \
  -e LEARN_SECS -e QUIET_SECS -e RATE -e ATTACK_SECS -e LEARN_ARGS -e ENFORCE -e SENSOR \
  -e STEPS -e CHAIN_STEPS -e SECS -e THREADS -e WIDE -e BACKUP_SECS \
  helix-lab-base bash "/lab/${LAB_SCRIPT:-run.sh}" "$NAME"
