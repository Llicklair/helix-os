#!/usr/bin/env bash
# What Wine copes without: the same run with calls Hélix lacks made to fail (strace's fault
# injection), and which fcntl commands and signal flags it uses.
W=/usr/lib/wine/wine64
export WINEPREFIX=/tmp/pfx WINEDEBUG=-all HOME=/root
$W wineboot --init > /dev/null 2>&1
/usr/lib/wine/wineserver -w
for fail in "epoll_create,epoll_create1:error=ENOSYS" "sched_setaffinity,sched_getaffinity:error=ENOSYS" "getxattr,fgetxattr:error=EOPNOTSUPP" "sysinfo:error=ENOSYS"; do
  echo "a b c" | strace -f -qq -o /dev/null -e trace=none -e inject="$fail" $W /t/bin/winhello.exe uno dos > /t/inj.txt 2>&1
  echo "$fail -> exit $?, $(tr '\n' '|' < /t/inj.txt | cut -c1-160)"
  /usr/lib/wine/wineserver -k 2>/dev/null; sleep 1
done
grep -E "fcntl\(" /t/trace2.txt | grep -oE "F_[A-Z_0-9]+" | sort | uniq -c
grep -E "rt_sigaction\(" /t/trace2.txt | grep -oE "sa_flags=[A-Z_|]+" | sort | uniq -c
grep -E "rt_sigaction\(SIG(USR1|QUIT|SEGV|BUS|ILL|TRAP|FPE|INT|ABRT|USR2)" /t/trace2.txt | awk '{print $2}' | sort | uniq -c | head
