#!/bin/sh
# helix.service: lays out its delegated cgroup subtree, starts the protected service in
# `watched`, and runs the immune system with the law enforced in the kernel.
set -eu

ROOT=/sys/fs/cgroup$(sed -n 's/^0:://p' /proc/self/cgroup)   # /sys/fs/cgroup/system.slice/helix.service
mkdir -p /var/lib/helix /run/helix

# No processes in a cgroup that has children: helix itself goes to `self` first.
mkdir -p "$ROOT/self" "$ROOT/watched" "$ROOT/limited" "$ROOT/quarantine"
echo $$ > "$ROOT/self/cgroup.procs"
echo +cpu > "$ROOT/cgroup.subtree_control" 2> /dev/null && echo "10000 100000" > "$ROOT/limited/cpu.max" \
  || echo "helix: no cpu controller delegated: limited will not cap CPU" >&2
echo 1 > "$ROOT/quarantine/cgroup.freeze"

# The protected service: the lab's notes service.
mkdir -p /srv/notes /srv/uploads
[ -e /srv/notes/note-1.txt ] || for i in 1 2 3 4 5; do echo "note $i: remember the milk" > "/srv/notes/note-$i.txt"; done
sh -c "echo \$\$ > '$ROOT/watched/cgroup.procs'; exec python3 /usr/lib/helix/service/app.py" &

exec helix watch --state /var/lib/helix/state.json --policy /etc/helix/policy.hx \
  --audit /var/lib/helix/audit.jsonl --control /run/helix --evidence /var/lib/helix/evidence \
  --cgroups "$ROOT" --sensor /usr/lib/helix/helix-sensor --enforce /usr/lib/helix/helix-enforcer
