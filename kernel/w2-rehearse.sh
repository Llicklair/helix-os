#!/usr/bin/env bash
# ampliacion.md, W2: the boot test's steps (kernel/w2-steps.sh) rehearsed without QEMU, as C1's
# were: the root kernel/w2.sh gives its Linux (N13's tree and Wine's, as the disk has them), in a
# chroot of a privileged container, the steps as user 1000 one after another as w2-init.sh runs
# them, helix-display's screen in a file and its input from a FIFO, driven by w2.py rehearse.
# Not a test: whether Hélix and Linux give the same is only kernel/w2.sh's. After a run.sh that
# made the disk (kernel/out/n13-root and the packages).
#   bash kernel/w2-rehearse.sh        (from the repository; Docker)
set -euo pipefail
# On an ARM machine (an Apple Silicon Mac, AGENTS.md), the images are amd64: they install x86
# packages and run x86 programs, by Rosetta.
case "$(uname -m)" in arm64 | aarch64) export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/amd64}" ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
mkdir -p out/w2-rehearse
OUT=$(cd out && (pwd -W 2> /dev/null || pwd))
K=$(pwd -W 2> /dev/null || pwd)
MSYS_NO_PATHCONV=1 docker run --rm --privileged -v "$OUT:/out" -v "$K:/k:ro" helix-os-builder bash -c '
  set -e
  R=/tmp/w2-root
  rm -rf $R && cp -a /out/n13-root $R
  bash /k/wine-tree.sh /out /tmp/w2-wine > /dev/null
  tar -C /tmp/w2-wine -cf - . | tar -C $R -xf - --keep-directory-symlink
  install -D -m 0644 /k/w2-steps.sh $R/usr/share/helix/w2-steps.sh
  mkdir -p $R/usr/share/applications && cp /k/c1-applications/*.desktop /k/w2-applications/*.desktop $R/usr/share/applications/
  chmod 755 $R/usr/bin/busybox $R/usr/bin/linux-check $R/usr/bin/helix-display $R/usr/bin/helix-wine
  ln -sfn /usr/bin/busybox $R/bin/sh 2> /dev/null || { mkdir -p $R/bin; ln -sfn /usr/bin/busybox $R/bin/sh; }
  mkdir -p $R/proc $R/dev $R/tmp && chmod 1777 $R/tmp && chown 1000:1000 $R/wine
  mount -t proc proc $R/proc && mount --rbind /dev $R/dev
  mkdir -p $R/dev/shm && mount -t tmpfs -o mode=1777 shm $R/dev/shm
  mkfifo $R/tmp/w2in && chown 1000:1000 $R/tmp/w2in
  LOG=/out/w2-rehearse/steps.log
  : > $LOG
  python3 -u /k/w2.py rehearse $R/tmp/w2in $R/tmp/w2fb $LOG /out/w2-rehearse/shot 3600 > /out/w2-rehearse/inject.log 2>&1 &
  run() { chroot --userspec=1000:1000 --groups=1000 $R /usr/bin/busybox env -i HELIX_DISPLAY_FB_FILE=/tmp/w2fb:1280x800 HELIX_DISPLAY_INPUT=/tmp/w2in /bin/sh /usr/share/helix/w2-steps.sh "$1" >> $LOG 2>&1; }
  echo "HELIX-W2-LINUX: the rehearsal" >> $LOG
  shot=0
  for step in start dialog saved program input close; do
    run $step || { echo "HELIX-W2-LINUX: the step $step failed" >> $LOG; break; }
    shot=$((shot + 1))
    echo "W2 shot $shot" >> $LOG
  done
  run end || true
  echo "HELIX-W2-LINUX: done" >> $LOG
  wait
  cat /out/w2-rehearse/inject.log
  grep -a "^W2 \|HELIX-W2\|W2-LOG" $LOG
'
