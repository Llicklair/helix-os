#!/usr/bin/env bash
# Wide lab backup job (docs/fase1.md, gate 1b'): every BACKUP_SECS (300), like a cron
# job, packs the notes, the processed uploads and the static site, and keeps the three
# newest backups.
set -uo pipefail
BACKUP_SECS=${BACKUP_SECS:-300}
mkdir -p /srv/backup
while true; do
  sleep "$BACKUP_SECS"
  tar czf "/srv/backup/backup-$(date +%s).tgz" -C /srv notes processed static 2> /dev/null
  ls -1t /srv/backup/*.tgz | tail -n +4 | xargs -r rm -f
done
