#!/usr/bin/env bash
# Hito N10's research (docs/nucleo.md), inside helix-wine-ref (lab/wine/Dockerfile) as root,
# with /src (the Windows programs, their inputs, Windows 10's outputs in /src/out) and /t (this
# folder, for what it writes) mounted. Ubuntu's Wine runs the candidate cases as user 1000:
#   1. as on any Linux, traced (strace -f -y -z), to learn every path they touch;
#   2. in the smallest tree with those paths (mintree.py), with no /proc, /sys or /dev but
#      /dev/null, as on Hélix's disk;
#   3. the same, with the calls Hélix does not have made to fail (ENOSYS).
# Each run's outputs are compared with Windows 10's.
set -u
export DEBIAN_FRONTEND=noninteractive
apt-get install -y -qq python3 > /dev/null 2>&1
W=/usr/lib/wine/wine64
S=/usr/lib/wine/wineserver
OUT=/t/n10
[ -z "${KEEP:-}" ] && rm -rf $OUT
mkdir -p $OUT/trace
mkdir -p /wine /w && cp -r /src/run /w/run && cp /src/windows-check.exe /src/busybox.exe /src/in.txt /w/
chown -R 1000:1000 /wine /w
as() { python3 /t/run-in.py "$@"; }

# The prefix, as Wine makes it.
as / /w/run $W wineboot --init > /dev/null 2>&1
as / /w/run $S -w
echo disable > /wine/pfx/.update-timestamp
chown 1000:1000 /wine/pfx/.update-timestamp

# Each case: its program and arguments, apart by tabs.
T=$'\t'
CASES=(
  "../windows-check.exe${T}uno${T}dos tres"
  "../busybox.exe${T}sha256sum${T}f.txt"
  "../busybox.exe${T}sh${T}-c${T}echo hola | tr a-z A-Z"
  "../busybox.exe${T}sh${T}-c${T}seq 1 5 | wc -l"
  "../busybox.exe${T}ls"
  "../busybox.exe${T}printf${T}%s %d %x\n${T}texto${T}42${T}255"
  "../busybox.exe${T}sh${T}-c${T}mkdir d; echo uno > d/a; cat d/a; rm -r d; echo \$?"
  "../busybox.exe${T}expr${T}6${T}+${T}36"
  "../busybox.exe${T}sh${T}-c${T}x=\$(echo dentro); echo fuera: \$x"
  "../busybox.exe${T}wc${T}-c${T}f.txt"
  "../busybox.exe${T}sh${T}-c${T}for i in 1 2 3; do echo \$i; done | sort -r"
  "../busybox.exe${T}cat${T}nada"
)

# The cases of one run: the server kept up (-p), a warm-up, then each case; `pre` goes before
# each command (strace, or nothing).
run_all() {
  local root=$1 tag=$2; shift 2
  local pre=("$@")
  mkdir -p $OUT/$tag
  "${pre[@]}" python3 /t/run-in.py "$root" /w/run $S -p > /dev/null 2>&1 &
  sleep 2
  # The warm-up starts the session's services, which stay while the server does: in the
  # background, waited for by its output.
  local t0=$(date +%s%N)
  [ -n "${TRACE:-}" ] && pre=(strace -f -y -z -o $OUT/trace/$tag-warm.txt)
  "${pre[@]}" python3 /t/run-in.py "$root" /w/run $W ../windows-check.exe child > $OUT/$tag/warm.txt 2>&1 &
  for _ in $(seq 600); do grep -q "hola del hijo" $OUT/$tag/warm.txt && break; sleep 0.1; done
  sleep 1
  echo "$tag: warm-up $((($(date +%s%N) - t0) / 1000000)) ms: $(cat $OUT/$tag/warm.txt)"
  local n=0
  for c in "${CASES[@]}"; do
    n=$((n + 1))
    IFS=$'\t' read -r -a argv <<< "$c"
    local input=/dev/null
    [ $n = 1 ] && input=/w/in.txt
    [ -n "${TRACE:-}" ] && pre=(strace -f -y -z -o $OUT/trace/$tag-$n.txt)
    t0=$(date +%s%N)
    "${pre[@]}" python3 /t/run-in.py "$root" /w/run $W "${argv[@]}" < $input > $OUT/$tag/$n.txt 2> $OUT/$tag/$n.err
    echo $? > $OUT/$tag/$n.code
    local ms=$((($(date +%s%N) - t0) / 1000000))
    local same=differs
    if cmp -s $OUT/$tag/$n.txt /src/out/$n.txt && cmp -s $OUT/$tag/$n.err /src/out/$n.err \
      && [ "$(cat $OUT/$tag/$n.code)" = "$(tr -d ' \r\n' < /src/out/$n.code)" ]; then
      same="the same as Windows 10"
    fi
    echo "$tag: case $n: exit $(cat $OUT/$tag/$n.code), $ms ms, $same"
  done
  python3 /t/run-in.py "$root" /w/run $S -k > /dev/null 2>&1
  wait
}

# 1. Traced, on the whole system: the server too (KEEP=1: the traces of an earlier run).
[ -z "${KEEP:-}" ] && TRACE=1 run_all / linux strace -f -y -z -o $OUT/trace/server.txt
# Hito N9's kernel runs no scripts yet: what the paths of a traced run say.
# What the traces touched, but the tracing's own (Python, /t, /src) and /tmp, which Hélix
# empties; and the programs' interpreter, which the kernel opens for execve.
python3 /t/paths.py --cwd /w/run $OUT/trace/*.txt \
  | grep -v -e '^/t/' -e '^/src' -e '^/tmp/' -e 'python3' -e '^/usr/lib/python' > $OUT/paths.txt
echo /lib64/ld-linux-x86-64.so.2 >> $OUT/paths.txt
# And the shell of /usr/lib/wine/wineserver, a script (on Hélix, BusyBox's sh).
printf '%s
' /bin/sh /usr/bin/dash >> $OUT/paths.txt
echo "paths touched: $(wc -l < $OUT/paths.txt)"

# 2. The smallest tree.
rm -rf /min && python3 /t/mintree.py $OUT/paths.txt /min
mkdir -p /min/dev /min/tmp && chmod 1777 /min/tmp && mknod -m 666 /min/dev/null c 1 3
# Of /proc, Hélix has only where a process's program is (readlink of /proc/self/exe): here, a
# link to where Wine's programs are, all of them in the same folder.
mkdir -p /min/proc/self && ln -s /usr/lib/wine/wine64 /min/proc/self/exe
# Everything is user 1000's, as on Hélix's disk.
chown -R -h 1000:1000 /min && chown 0:0 /min/dev/null
du -sh /min | sed 's/^/tree: /'
(cd /min && find . -type f -printf '%s %p\n' | sort -rn | head -25) > $OUT/biggest.txt
(cd /min && find . \( -type f -o -type l \) | sort) > $OUT/tree.txt
run_all /min tree

# 3. The same, without the calls Hélix lacks.
MISSING=fstatfs,statfs,prctl,fadvise64,rseq,epoll_create,epoll_create1,epoll_ctl,epoll_wait,epoll_pwait,getxattr,fgetxattr,lgetxattr,sysinfo,clone3,statx,inotify_init1,eventfd2,signalfd4,timerfd_create,memfd_create,sendfile,copy_file_range,close_range,pidfd_open,faccessat2
run_all /min injected strace -f -qq -o /dev/null -e trace=none -e inject=$MISSING:error=ENOSYS
