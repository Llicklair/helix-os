# Hélix Live: on the first console, the immune system's live view (Ctrl+C for a shell).
if [ "$(tty)" = /dev/tty1 ]; then
  helix top --control /run/helix --audit /var/lib/helix/audit.jsonl --width 120
fi
