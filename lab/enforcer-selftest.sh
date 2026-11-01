#!/usr/bin/env bash
# Self-test of helix-enforcer on its own (no helix): inside the watched cgroup the
# rules block before the call takes effect; outside it nothing changes.
# Runs inside the lab container: bash /lab/enforcer-selftest.sh
set -uo pipefail
ENFORCER=${ENFORCER:-/usr/local/bin/helix-enforcer}
bash /lab/setup-cgroups.sh
W=$(stat -c %i /sys/fs/cgroup/helix/watched)
L=$(stat -c %i /sys/fs/cgroup/helix/limited)
Q=$(stat -c %i /sys/fs/cgroup/helix/quarantine)
cat > /tmp/rules <<'EOF'
read 1 * exact /etc/shadow
write 2 * prefix /root/.ssh/
connect 3 * - 25
read 4 cat exact /etc/hostname
EOF
"$ENFORCER" /tmp/rules "$W" "$L" "$Q" > /tmp/enforcer.out 2> /tmp/enforcer.err &
EP=$!
for _ in $(seq 1 50); do grep -q READY /tmp/enforcer.out && break; sleep 0.2; done
grep READY /tmp/enforcer.out || { echo "FAIL: enforcer did not start"; cat /tmp/enforcer.err; exit 1; }

inside() { bash -c 'echo $$ > /sys/fs/cgroup/helix/watched/cgroup.procs; '"$1"; }
fails=0
expect() { # $1 = description, $2 = expected (ok|denied), $3 = command
  if eval "$3" > /dev/null 2>&1; then got=ok; else got=denied; fi
  if [ "$got" = "$2" ]; then echo "  pass: $1 -> $got"; else echo "  FAIL: $1 -> $got (expected $2)"; fails=$((fails + 1)); fi
}
expect "inside: read /etc/shadow" denied "inside 'cat /etc/shadow'"
expect "inside: read /etc/shadow through ../" denied "inside 'cat /srv/../etc/../etc/shadow'"
expect "inside: read /etc/passwd" ok "inside 'cat /etc/passwd'"
expect "inside: append a key to /root/.ssh/authorized_keys" denied "inside 'mkdir -p /root/.ssh; echo key >> /root/.ssh/authorized_keys'"
expect "inside: read /root/.ssh/authorized_keys (only writes are forbidden)" ok "inside 'touch /root/.ssh/x 2>/dev/null; cat /root/.ssh/x'"
expect "inside: connect to port 25" denied "inside 'python3 -c \"import socket; socket.create_connection((\\\"127.0.0.1\\\", 25), timeout=1)\"'"
expect "inside: cat reads /etc/hostname (rule only for cat)" denied "inside 'cat /etc/hostname'"
expect "inside: head reads /etc/hostname" ok "inside 'head -c1 /etc/hostname'"
expect "OUTSIDE the watched cgroups: read /etc/shadow" ok "cat /etc/shadow"
expect "OUTSIDE: connect to port 25 is refused by nobody but the closed port" denied "python3 -c 'import socket; socket.create_connection((\"127.0.0.1\", 25), timeout=1)'"
kill "$EP"; wait "$EP" 2> /dev/null
echo "enforcer reported:"; grep -E "^(D|L) " /tmp/enforcer.out | sed 's/^/  /'
outside_err=$(python3 -c 'import socket
try: socket.create_connection(("127.0.0.1", 25), timeout=1)
except Exception as e: print(type(e).__name__)')
echo "outside connect error is $outside_err (ConnectionRefusedError = not us)"
[ "$fails" = 0 ] && echo "SELFTEST PASSED" || { echo "SELFTEST FAILED: $fails"; exit 1; }
