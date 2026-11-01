#!/usr/bin/env bash
# Builds the cgroup v2 layout helix acts on (inside the lab container):
#   /sys/fs/cgroup/system            everything not watched: helix, bpftrace, traffic, attacker
#   /sys/fs/cgroup/helix/watched     the service
#   /sys/fs/cgroup/helix/limited     cpu.max = 10 % of one CPU
#   /sys/fs/cgroup/helix/quarantine  frozen (cgroup.freeze = 1)
set -euo pipefail
mount -t tracefs nodev /sys/kernel/tracing 2>/dev/null || true
cd /sys/fs/cgroup
mkdir -p system
for p in $(cat cgroup.procs); do echo "$p" > system/cgroup.procs 2>/dev/null || true; done
echo +cpu > cgroup.subtree_control
mkdir -p helix
echo +cpu > helix/cgroup.subtree_control
mkdir -p helix/watched helix/limited helix/quarantine
echo "10000 100000" > helix/limited/cpu.max
echo 1 > helix/quarantine/cgroup.freeze
