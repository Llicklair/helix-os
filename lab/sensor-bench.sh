#!/usr/bin/env bash
# Sensor bench (docs/fase1.md, improvement 2: C3-C5), inside the lab container.
# A load generator in the watched cgroup makes getppid calls at fixed rates. Each
# sensor reports them alone (to a file) and through `helix capture`, and
# lab/bench-report.py compares what was made with what arrived and with what the
# sensor said it lost. It also measures how much each sensor slows the generator.
#
#   LAB_SCRIPT=sensor-bench.sh bash lab/lab.sh bench
#
# Environment: STEPS (rates for the sensor alone), CHAIN_STEPS (rates through
#              helix capture), SECS per step (10), THREADS of the generator (4).
set -uo pipefail

NAME=${1:-bench}
OUT=/lab/out/$NAME
STEPS=${STEPS:-10000 30000 100000 300000 1000000 3000000}
CHAIN_STEPS=${CHAIN_STEPS:-10000 30000 100000 300000}
SECS=${SECS:-10}
THREADS=${THREADS:-4}
CORE=/usr/local/bin/helix-sensor
SCRIPT=/usr/local/share/helix/sensor.bt
TICK=$(getconf CLK_TCK)

rm -rf "$OUT" && mkdir -p "$OUT"
bash /lab/setup-cgroups.sh
gcc -O2 -pthread -o /tmp/load /lab/bench/load.c || exit 2
W=/sys/fs/cgroup/helix
IDS=$(for g in watched limited quarantine; do stat -c %i "$W/$g"; done | tr '\n' ' ')
ROWS=$OUT/bench.tsv
printf 'mode\tsensor\ttarget\tcalls\tseconds\treceived\tlost_reported\twarned\tsensor_cpu_s\n' > "$ROWS"
echo "$NAME STEPS=$STEPS CHAIN_STEPS=$CHAIN_STEPS SECS=$SECS THREADS=$THREADS nproc=$(nproc) $(uname -r)" \
  > "$OUT/config.txt"
log() { echo "[bench $(date +%T)] $*" | tee -a "$OUT/bench.log"; }

# The generator, moved into the watched cgroup before it starts.
load() { bash -c 'echo $$ > /sys/fs/cgroup/helix/watched/cgroup.procs; exec /tmp/load "$@"' _ "$@"; }
wait_for() { for _ in $(seq 200); do grep -q "$1" "$2" 2> /dev/null && return 0; sleep 0.1; done; return 1; }
cpu_s() { awk -v t="$TICK" '{printf "%.2f", ($14 + $15) / t}' "/proc/$1/stat" 2> /dev/null || echo 0; }
# Starts a sensor alone, writing to $2; sets PID.
start_alone() {
  if [ "$1" = core ]; then
    $CORE $IDS > "$2" 2> "$2.err" &
    PID=$!
    wait_for '^READY' "$2"
  else
    BPFTRACE_MAX_STRLEN=200 bpftrace -B line "$SCRIPT" $IDS > "$2" 2> "$2.err" &
    PID=$!
    wait_for '^Attaching' "$2"
  fi
}
# What a sensor said it lost: helix-sensor's last `L <n>`, or bpftrace's "Lost N events".
lost_in() {
  if [ "$1" = core ]; then grep -h '^L ' "${@:2}" | tail -1 | cut -d' ' -f2
  else grep -ho 'Lost [0-9]* events' "${@:2}" | awk '{s += $2} END {print s + 0}'; fi
}
row() { printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$@" >> "$ROWS"; }

# --- How much each sensor slows the watched process (generator flat out, 1 thread) ---
for s in none core bpftrace; do
  log "overhead: $s"
  [ "$s" != none ] && start_alone "$s" /tmp/overhead.out
  read -r calls secs < <(load 0 5 1)
  cpu=0
  [ "$s" != none ] && { cpu=$(cpu_s "$PID"); kill -INT "$PID"; wait "$PID" 2> /dev/null; }
  row overhead "$s" 0 "$calls" "$secs" - - - "$cpu"
  rm -f /tmp/overhead.out /tmp/overhead.out.err
done

# --- C3: the sensor alone, writing to a file ------------------------------------
for s in core bpftrace; do
  for rate in $STEPS; do
    log "alone: $s at $rate/s"
    f=/tmp/alone.out
    rm -f "$f" "$f.err"
    start_alone "$s" "$f"
    read -r calls secs < <(load "$rate" "$SECS" "$THREADS")
    sleep 3 # let it drain
    cpu=$(cpu_s "$PID")
    kill -INT "$PID"
    wait "$PID" 2> /dev/null
    received=$(grep -c '^S [0-9]* 110$' "$f")
    lost=$(lost_in "$s" "$f" "$f.err")
    lost=${lost:-0}
    row alone "$s" "$rate" "$calls" "$secs" "$received" "$lost" "$([ "$lost" -gt 0 ] && echo 1 || echo 0)" "$cpu"
    cp "$f.err" "$OUT/alone-$s-$rate.err" 2> /dev/null
    rm -f "$f" "$f.err"
  done
done

# --- C4: the whole chain, helix capture writing the capture file -----------------
for s in core bpftrace; do
  flag=$CORE
  [ "$s" = bpftrace ] && flag=bpftrace
  for rate in $CHAIN_STEPS; do
    log "chain: $s at $rate/s"
    cap=/tmp/chain.log
    rm -f "$cap"
    helix capture --out "$cap" --seconds $((SECS + 14)) --sensor "$flag" 2> "$OUT/chain-$s-$rate.err" &
    CAP=$!
    sleep 5
    read -r calls secs < <(load "$rate" "$SECS" "$THREADS")
    wait "$CAP"
    received=$(grep -c '^S [0-9]* 110$' "$cap")
    e="$OUT/chain-$s-$rate.err"
    if [ "$s" = core ]; then lost=$(grep -o '[0-9]* events lost so far' "$e" | tail -1 | cut -d' ' -f1)
    else lost=$(lost_in bpftrace "$e"); fi
    lost=${lost:-0}
    warned=$(grep -qi 'lost' "$e" && echo 1 || echo 0)
    row chain "$s" "$rate" "$calls" "$secs" "$received" "$lost" "$warned" -
    rm -f "$cap"
  done
done

python3 /lab/bench-report.py "$OUT" | tee "$OUT/bench.md"
exit "${PIPESTATUS[0]}"
