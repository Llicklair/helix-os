#!/usr/bin/env bash
# The lab, inside the container (started by lab/lab.sh): learn, watch quietly,
# attack, remember, and check gate 1b (docs/fase1.md), or gate 1b' with WIDE=1.
#
# Environment: LEARN_SECS (300), QUIET_SECS (300), RATE requests/s (8),
#              ATTACK_SECS per attack (20), LEARN_ARGS (extra `helix learn` flags),
#              ENFORCE (1: block kernel-expressible rules with helix-enforcer; 0: reactive only),
#              SENSOR (a helix-sensor path or "bpftrace"; default /usr/local/bin/helix-sensor),
#              WIDE (1: the wide lab of gate 1b': nginx, a worker and a backup job too),
#              BACKUP_SECS (300: how often the wide lab's backup job runs).
set -uo pipefail

NAME=${1:-run}
OUT=/lab/out/$NAME
LEARN_SECS=${LEARN_SECS:-300}
QUIET_SECS=${QUIET_SECS:-300}
RATE=${RATE:-8}
ATTACK_SECS=${ATTACK_SECS:-20}
LEARN_ARGS=${LEARN_ARGS:-}
ENFORCE=${ENFORCE:-1}
SENSOR=${SENSOR:-/usr/local/bin/helix-sensor}
WIDE=${WIDE:-0}
export BACKUP_SECS=${BACKUP_SECS:-300}
TRAFFIC_MODE=
[ "$WIDE" = 1 ] && TRAFFIC_MODE=wide
CTL=$OUT/control
OPERATOR="lab operator (scripted)"
export OUT

rm -rf "$OUT" && mkdir -p "$OUT" "$CTL"
now() { date +%s%3N; }
mark() { printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" >> "$OUT/timeline.tsv"; }
log() { echo "[lab $(date +%T)] $*" | tee -a "$OUT/lab.log"; }

source /lab/attacks.sh
bash /lab/setup-cgroups.sh
echo "$NAME LEARN_SECS=$LEARN_SECS QUIET_SECS=$QUIET_SECS RATE=$RATE LEARN_ARGS=$LEARN_ARGS ENFORCE=$ENFORCE SENSOR=$SENSOR WIDE=$WIDE BACKUP_SECS=$BACKUP_SECS" > "$OUT/config.txt"
helix --help > /dev/null || { log "helix binary missing"; exit 2; }

# --- The service (watched) and the attacker's infrastructure (not watched) -----
mkdir -p /srv/notes /srv/uploads
for i in $(seq 1 20); do yes "note $i: remember the milk" | head -n $((i * 7)) > /srv/notes/note-$i.txt; done
bash -c 'echo $$ > /sys/fs/cgroup/helix/watched/cgroup.procs; exec python3 /lab/service/app.py' &
SERVER=$!
python3 -m http.server 8000 --bind 127.0.0.1 --directory /lab/attacker > /dev/null 2>&1 &
nc -lk 3333 > "$OUT/pool.log" 2>&1 &
for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:8080/ && break; sleep 0.2; done
log "service up as pid $SERVER"

# --- The wide lab (gate 1b'): nginx in front, a worker and a backup job, all watched -
if [ "$WIDE" = 1 ]; then
  mkdir -p /srv/static/docs /srv/processed /srv/backup
  echo "<h1>notes</h1><p>a small notes service</p>" > /srv/static/index.html
  echo "<h1>about</h1><p>notes, word counts and uploads</p>" > /srv/static/about.html
  for page in guide faq; do yes "<p>$page: how to use the notes service</p>" | head -n 40 > "/srv/static/docs/$page.html"; done
  echo "body { font-family: sans-serif; }" > /srv/static/style.css
  echo "uploads 0" > /srv/static/stats.txt
  in_watched() { bash -c 'echo $$ > /sys/fs/cgroup/helix/watched/cgroup.procs; exec "$@"' _ "$@"; }
  in_watched nginx -c /lab/service/nginx.conf -g "daemon off;" &
  in_watched python3 /lab/service/worker.py 2>> "$OUT/lab.log" &
  in_watched bash /lab/service/backup.sh &
  for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:8081/ && break; sleep 0.2; done
  curl -s -o /dev/null http://127.0.0.1:8081/app/ || log "nginx proxy is not answering"
  log "wide lab: nginx, worker and backup job (every ${BACKUP_SECS}s) up"
fi

# --- 1. Learn self -------------------------------------------------------------
log "learning: ${LEARN_SECS}s of legitimate traffic at ${RATE} req/s"
python3 /lab/traffic.py "$LEARN_SECS" "$RATE" 1 $TRAFFIC_MODE 2>> "$OUT/lab.log" &
helix capture --out "$OUT/capture.log" --seconds "$LEARN_SECS" --sensor "$SENSOR" 2>> "$OUT/lab.log"
wait $!
# shellcheck disable=SC2086
helix learn --events "$OUT/capture.log" --out "$OUT/state.json" $LEARN_ARGS | tee "$OUT/learn.txt"

# --- 2. Watch, quiet: only unseen legitimate traffic ---------------------------
ENFORCE_FLAGS=()
[ "$ENFORCE" = 1 ] && ENFORCE_FLAGS=(--enforce /usr/local/bin/helix-enforcer)
helix watch --state "$OUT/state.json" --policy /lab/policy.hx --audit "$OUT/audit.jsonl" \
  --control "$CTL" --evidence "$OUT/evidence" --sensor "$SENSOR" "${ENFORCE_FLAGS[@]}" > "$OUT/alerts.log" 2>> "$OUT/lab.log" &
WATCH=$!
sleep 3
# Scope: this script runs outside the watched cgroups, and blocking must not reach it.
scope() {
  if head -c 1 /etc/shadow > /dev/null 2>&1; then echo "$1: outside read of /etc/shadow allowed"
  else echo "$1: outside read of /etc/shadow DENIED"; fi >> "$OUT/scope.txt"
}
scope "after start"
log "quiet window: ${QUIET_SECS}s of unseen legitimate traffic"
s=$(now); python3 /lab/traffic.py "$QUIET_SECS" "$RATE" 2 $TRAFFIC_MODE 2>> "$OUT/lab.log"; mark quiet traffic "$s" "$(now)"

# --- 3. Attacks, with legitimate traffic going on -------------------------------
python3 /lab/traffic.py 100000 "$RATE" 3 $TRAFFIC_MODE 2>> "$OUT/lab.log" &
BG=$!
release_service() {
  if ! grep -q "helix/watched" "/proc/$SERVER/cgroup"; then
    log "service is under a measure after $1: the operator releases it"
    helix revert "$SERVER" --who "$OPERATOR" --why "service restored after the $1 attack; evidence kept" \
      --control "$CTL" | tee -a "$OUT/lab.log"
  fi
}
for a in traversal reverse_shell miner persistence recon; do
  log "attack: $a"
  s=$(now); "attack_$a"; sleep "$ATTACK_SECS"; mark attack "$a" "$s" "$(now)"
  release_service "$a"
done

# --- 4. Memory: confirm the reverse shell, then try it again ---------------------
TID=$(python3 /lab/gate.py --find "$OUT" reverse_shell bash)
if [ -n "$TID" ]; then
  helix confirm "$TID" "reverse shell" --who "$OPERATOR" --why "the bash that called the attacker back" \
    --control "$CTL" | tee -a "$OUT/lab.log"
else
  log "no escalated bash in the reverse shell attack: nothing to confirm"
fi
log "attack: reverse_shell (again)"
s=$(now); attack_reverse_shell reverse_shell_again; sleep "$ATTACK_SECS"; mark attack reverse_shell_again "$s" "$(now)"
release_service reverse_shell_again

# --- 5. Stop and check -----------------------------------------------------------
scope "after the attacks"
kill "$BG" 2> /dev/null
helix stop --control "$CTL" > /dev/null
wait "$WATCH"
helix audit verify "$OUT/audit.jsonl" | tee "$OUT/audit-verify.txt"
python3 /lab/gate.py "$OUT" | tee "$OUT/gate.md"
for g in quarantine limited; do echo 1 > "/sys/fs/cgroup/helix/$g/cgroup.kill" 2> /dev/null; done
log "done"
