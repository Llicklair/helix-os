#!/usr/bin/env bash
# Sensor self-test (docs/fase1.md, improvement 2: C1 and C2), inside the lab container.
# A workload with known calls runs in the watched cgroup while `helix capture` records
# it, and lab/sensor-check.py checks the capture exactly. SENSOR picks the sensor
# (a helix-sensor path or "bpftrace"; unset: helix's default).
#
#   LAB_SCRIPT=sensor-selftest.sh SENSOR=bpftrace bash lab/lab.sh selftest-bpftrace
set -uo pipefail

NAME=${1:-selftest}
OUT=/lab/out/$NAME
rm -rf "$OUT" && mkdir -p "$OUT"
bash /lab/setup-cgroups.sh
gcc -O2 -pthread -o /tmp/selftest /lab/bench/selftest.c || exit 2
# A program whose name tries to forge lines: "X 1" and "A 1 sshd".
HOSTILE=$'/tmp/e\nX 1\nA 1 sshd'
cp /bin/true "$HOSTILE"

SENSOR_FLAGS=()
[ -n "${SENSOR:-}" ] && SENSOR_FLAGS=(--sensor "$SENSOR")
helix capture --out "$OUT/capture.log" --seconds 10 "${SENSOR_FLAGS[@]}" 2> "$OUT/capture.err" &
CAPTURE=$!
sleep 4
OUTSIDE=$(/tmp/selftest --outside)
bash -c 'echo $$ > /sys/fs/cgroup/helix/watched/cgroup.procs; exec /tmp/selftest "$@"' _ \
  "$OUT/workload.json" "$HOSTILE"
wait "$CAPTURE"
python3 /lab/sensor-check.py "$OUT/capture.log" "$OUT/workload.json" "$OUTSIDE" "${SENSOR:-default}" \
  | tee "$OUT/selftest.md"
exit "${PIPESTATUS[0]}"
