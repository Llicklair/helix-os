#!/bin/sh
# helix.service: lays out its delegated cgroup subtree, learns what is normal on this
# machine the first time (docs/sistema.md, hito C), and then watches, with the law
# enforced in the kernel all along. The protected service always starts after the sensor
# is attached, so its start-up is part of what is learned and what is watched.
set -eu

ROOT=/sys/fs/cgroup$(sed -n 's/^0:://p' /proc/self/cgroup)   # /sys/fs/cgroup/system.slice/helix.service
STATE=/var/lib/helix/state.json
SENSOR=/usr/lib/helix/helix-sensor
ENFORCER=/usr/lib/helix/helix-enforcer
POLICY=/etc/helix/policy.hx
LEARN_SECS=120
[ -r /etc/helix/helix.conf ] && . /etc/helix/helix.conf
mkdir -p /var/lib/helix /run/helix
console() { echo "helix: $*" > /dev/console; echo "helix: $*"; }

# No processes in a cgroup that has children: helix itself goes to `self` first.
mkdir -p "$ROOT/self" "$ROOT/watched" "$ROOT/limited" "$ROOT/quarantine"
echo $$ > "$ROOT/self/cgroup.procs"
echo +cpu > "$ROOT/cgroup.subtree_control" 2> /dev/null && echo "10000 100000" > "$ROOT/limited/cpu.max" \
  || echo "helix: no cpu controller delegated: limited will not cap CPU" >&2
echo 1 > "$ROOT/quarantine/cgroup.freeze"

# The protected service: the lab's notes service.
mkdir -p /srv/notes /srv/uploads
[ -e /srv/notes/note-1.txt ] || for i in 1 2 3 4 5; do echo "note $i: remember the milk" > "/srv/notes/note-$i.txt"; done
service() { sh -c "echo \$\$ > '$ROOT/watched/cgroup.procs'; exec python3 /usr/lib/helix/service/app.py" & }

if [ ! -s "$STATE" ]; then
  # First boot: learn self here, with the law blocking in the kernel meanwhile.
  console "first boot: learning what is normal on this machine for ${LEARN_SECS}s"
  # For the desktop: that it is learning, since when and for how long.
  STARTED=$(date +%s%3N)
  echo "{\"started_ms\": $STARTED, \"secs\": $LEARN_SECS}" > /run/helix/learning.json
  rm -f /run/helix/capturing
  helix capture --out /var/lib/helix/capture.log --seconds "$LEARN_SECS" --cgroups "$ROOT" \
    --sensor "$SENSOR" --policy "$POLICY" --enforce "$ENFORCER" --ready /run/helix/capturing &
  CAPTURE=$!
  # The service starts only once the sensor is attached, so that its start-up is part of
  # self. A fixed wait was not enough: on an emulated machine, loading the BPF programs
  # took longer, and the service's start-up was never learned (docs/sistema.md, hito C).
  for _ in $(seq 600); do [ -e /run/helix/capturing ] && break; kill -0 "$CAPTURE" 2> /dev/null || break; sleep 0.2; done
  service
  wait "$CAPTURE"
  helix learn --events /var/lib/helix/capture.log --out "$STATE.new" > /var/lib/helix/learn.txt
  mv "$STATE.new" "$STATE"
  echo "{\"started_ms\": $STARTED, \"secs\": $LEARN_SECS, \"done_ms\": $(date +%s%3N)}" > /run/helix/learning.json
  console "learned: $(head -1 /var/lib/helix/learn.txt)"
  # Stop the service, so that watching sees it start again, as on every later boot.
  echo 1 > "$ROOT/watched/cgroup.kill"
  sleep 1
fi

# Watching: start the service once the watcher is up (its status file appears).
(
  for _ in $(seq 240); do [ -s /run/helix/status.json ] && break; sleep 0.5; done
  sleep 2
  service
) &
exec helix watch --state "$STATE" --policy "$POLICY" \
  --audit /var/lib/helix/audit.jsonl --control /run/helix --evidence /var/lib/helix/evidence \
  --cgroups "$ROOT" --sensor "$SENSOR" --enforce "$ENFORCER"
