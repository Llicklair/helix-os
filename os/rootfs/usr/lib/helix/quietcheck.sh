#!/bin/sh
# helix-quietcheck.service (Hélix Live, test image): after the boot self-test, lets the
# protected service run under normal traffic for QUIET_SECS, then counts the legitimate
# processes the immune system took to limit or isolate at any time since this boot
# (docs/sistema.md, hito C, C2). Only the self-test's own attacker is not legitimate.
# It also checks that the traffic did reach the service: a frozen service is quiet too.
QUIET_SECS=${QUIET_SECS:-300}
MIN_SYSCALLS=1000
say() { echo "HELIX-QUIET: $*" > /dev/console; echo "HELIX-QUIET: $*"; }
syscalls() { grep -o '"syscalls": *[0-9]*' /run/helix/status.json | grep -o '[0-9]*$'; }

for _ in $(seq 1200); do [ -s /run/helix/selftest.done ] && break; sleep 1; done
[ -s /run/helix/selftest.done ] || { say "FAIL: the self-test never finished"; exit 1; }
before=$(syscalls)
say "watching ${QUIET_SECS}s of normal traffic"
sleep "$QUIET_SECS"
after=$(syscalls)
seen=$(( ${after:-0} - ${before:-0} ))
boot_ms=$(( $(sed -n 's/^btime //p' /proc/stat) * 1000 ))
python3 - "$boot_ms" "$(cat /run/helix/selftest.pid 2> /dev/null)" /var/lib/helix/audit.jsonl << 'EOF' > /run/helix/quiet.txt
import json, sys
boot_ms, attacker, path = int(sys.argv[1]), sys.argv[2], sys.argv[3]
strong = {}
for line in open(path):
    try:
        e = json.loads(line)
    except ValueError:
        continue
    if e["kind"] != "escalation" or e["time_ms"] < boot_ms:
        continue
    d = json.loads(e["detail"])
    if d["to"] in ("limit", "isolate") and str(d["pid"]) != attacker:
        strong[d["pid"]] = f'{d["program"]} -> {d["to"]}: {d["explanation"][:120]}'
print(len(strong))
for pid, what in strong.items():
    print(f"pid {pid} {what}")
EOF
n=$(head -1 /run/helix/quiet.txt)
tail -n +2 /run/helix/quiet.txt | while read -r l; do say "$l"; done
say "$n legitimate processes reached limit or isolate since boot (want 0); syscalls seen in the ${QUIET_SECS}s: $seen (want $MIN_SYSCALLS or more)"
[ "$n" = 0 ] && [ "$seen" -ge "$MIN_SYSCALLS" ] && say "PASS" || say "FAIL"
