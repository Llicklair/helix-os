#!/usr/bin/env bash
# Engine bench (docs/fase1.md, improvement 4), inside the lab image: replays recorded
# lab captures through `helix watch --events` with their learned state, three times
# each, and keeps what it decided (alerts and audit details, without times) so two
# builds can be compared for identical results.
#
#   docker run --rm -v "$(pwd -W)/lab:/lab" \
#     -v "$(pwd -W)/target/x86_64-unknown-linux-musl/release/helix:/usr/local/bin/helix:ro" \
#     helix-lab-base bash /lab/engine-bench.sh <name>
set -uo pipefail

NAME=${1:-engine}
OUT=/lab/out/$NAME
RUNS=${RUNS:-3}
rm -rf "$OUT" && mkdir -p "$OUT"
printf 'capture\trun\tlines\tsyscalls\tseconds\n' > "$OUT/engine.tsv"
for cap in gate-1b-core gate-1b-lsm; do
  dir=/lab/out/$cap
  lines=$(grep -c '' "$dir/capture.log")
  for run in $(seq "$RUNS"); do
    s=$(date +%s%N)
    helix watch --state "$dir/state.json" --events "$dir/capture.log" --policy /lab/policy.hx \
      --audit "/tmp/audit-$cap.jsonl" > "/tmp/alerts-$cap.log" 2> "/tmp/watch-$cap.err"
    e=$(date +%s%N)
    rm -f "/tmp/audit-$cap.jsonl.prev"
    syscalls=$(grep -o '"syscalls":[0-9]*' "/tmp/watch-$cap.err" | cut -d: -f2)
    printf '%s\t%s\t%s\t%s\t%s\n' "$cap" "$run" "$lines" "$syscalls" "$(awk -v n=$((e - s)) 'BEGIN {printf "%.3f", n / 1e9}')" \
      >> "$OUT/engine.tsv"
    # What was decided, without the times (the first field of an alert, time_ms and
    # the hashes in the audit), so it can be compared across builds.
    cut -d' ' -f2- "/tmp/alerts-$cap.log" > "$OUT/alerts-$cap.txt"
    python3 -c 'import json, sys
for l in open(sys.argv[1]):
    e = json.loads(l)
    if e["kind"] not in ("start", "stop"):
        print(e["kind"], e["detail"])' "/tmp/audit-$cap.jsonl" > "$OUT/audit-$cap.txt"
    rm -f "/tmp/audit-$cap.jsonl"
  done
done
python3 - "$OUT" <<'EOF' | tee "$OUT/engine.md"
import csv, statistics, sys
out = sys.argv[1]
rows = list(csv.DictReader(open(f"{out}/engine.tsv"), delimiter="\t"))
print(f"# Engine bench · {out}\n")
print("| Capture | Syscalls | Median seconds | Syscalls/s (median) |")
print("|---|---|---|---|")
for cap in dict.fromkeys(r["capture"] for r in rows):
    rs = [r for r in rows if r["capture"] == cap]
    med = statistics.median(float(r["seconds"]) for r in rs)
    n = int(rs[0]["syscalls"])
    print(f"| {cap} | {n:,} | {med:.3f} | {n / med:,.0f} |")
EOF
