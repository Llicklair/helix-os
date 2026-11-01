#!/bin/sh
# helix-selftest.service: once helix is watching, checks on this very machine that the law
# blocks in the kernel inside `watched` and nowhere else (docs/sistema.md, A2 and A3), and
# says so on the console.
ROOT=/sys/fs/cgroup/system.slice/helix.service
AUDIT=/var/lib/helix/audit.jsonl
say() { echo "HELIX-SELFTEST: $*" > /dev/console; echo "HELIX-SELFTEST: $*"; }

for _ in $(seq 900); do   # the first boot learns before it watches
  grep -q '"kind":"start"' "$AUDIT" 2> /dev/null && [ -s /run/helix/status.json ] && break
  sleep 1
done
if ! grep -q '"kind":"start"' "$AUDIT" 2> /dev/null; then
  say "FAIL: helix did not start"
  journalctl -u helix --no-pager -n 40 > /dev/console 2>&1
  exit 1
fi
sleep 3
say "kernel $(uname -r); $(grep -o '"detail":"watching[^"]*' "$AUDIT" | head -1 | cut -c11-)"

# The attacker's pid, for helix-quietcheck: the one process here that is not legitimate.
if sh -c "echo \$\$ > /run/helix/selftest.pid; echo \$\$ > '$ROOT/watched/cgroup.procs'; exec cat /etc/shadow" > /dev/null 2>&1; then inside=read; else inside=blocked; fi
if cat /etc/shadow > /dev/null 2>&1; then outside=read; else outside=blocked; fi
sleep 3
if grep -q 'BLOCKED in the kernel' "$AUDIT"; then audited=yes; else audited=no; fi
syscalls=$(grep -o '"syscalls": *[0-9]*' /run/helix/status.json | grep -o '[0-9]*$')
say "inside watched, read /etc/shadow: $inside (want blocked); outside: $outside (want read); in the audit: $audited (want yes); syscalls seen: ${syscalls:-0}"
if [ "$inside" = blocked ] && [ "$outside" = read ] && [ "$audited" = yes ] && [ "${syscalls:-0}" -gt 0 ]; then
  say "PASS"
else
  say "FAIL"
  journalctl -u helix --no-pager -n 40 > /dev/console 2>&1
fi
date +%s%3N > /run/helix/selftest.done   # for helix-quietcheck: what came after is normal use
