# Diagnostic only (never committed): reads probe.sh's traces. Which processes ran, the calls each
# group made and which of them Hélix's Linux personality lacks, socket families, executable
# mappings, ioctls and the files opened.
import collections
import glob
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
# Hélix's 116 calls (the N4.3 line of a boot log of n5, 2026-11-04).
HAVE = set("""read write open close stat fstat lstat poll lseek mmap mprotect munmap brk rt_sigaction
rt_sigprocmask ioctl pread64 readv writev access sched_yield madvise nanosleep getpid exit uname fcntl
getcwd readlink gettimeofday getrlimit getuid getgid geteuid getegid getppid sigaltstack arch_prctl
gettid time getdents64 set_tid_address clock_gettime clock_getres clock_nanosleep exit_group openat
newfstatat readlinkat faccessat set_robust_list prlimit64 getrandom memfd_create fallocate faccessat2
rt_sigreturn pipe dup dup2 clone fork vfork execve wait4 kill rt_sigpending rt_sigsuspend tkill tgkill
dup3 pipe2 futex sched_setaffinity sched_getaffinity socket connect accept sendto recvfrom sendmsg
recvmsg shutdown bind listen getsockname getpeername socketpair setsockopt getsockopt ppoll accept4
pwrite64 fsync fdatasync truncate ftruncate rename mkdir rmdir creat unlink symlink chmod fchmod umask
mkdirat unlinkat renameat symlinkat fchmodat utimensat renameat2 mincore sync syncfs""".split())

CALL = re.compile(r"^\d+:\d+:\d+\.\d+ (?:<\.\.\. )?([a-z_0-9]+)[( ]")
traces = sorted(glob.glob(os.path.join(HERE, sys.argv[1] if len(sys.argv) > 1 else ".", "trace", "*")))
procs = {}  # tid file -> (group, lines)
for t in traces:
    lines = open(t, encoding="utf-8", errors="replace").read().splitlines()
    procs[t] = lines

# A thread's program: the last execve in its file, or its parent's (strace -ff: one file per thread).
def program(lines):
    for l in lines:
        m = re.search(r'execve\("([^"]+)"', l)
        if m and "= 0" in l:
            return m.group(1)
    return None

group_calls = collections.defaultdict(collections.Counter)
names = {}
for t, lines in procs.items():
    p = program(lines) or "(thread)"
    names[t] = p
    for l in lines:
        m = CALL.match(l)
        if m:
            group_calls[os.path.basename(t).split(".")[0], p][m.group(1)] += 1

print("== processes (execve) ==")
for t, p in names.items():
    if p != "(thread)":
        print(os.path.basename(t), p)
print("threads:", sum(1 for p in names.values() if p == "(thread)"))

allc = collections.Counter()
for c in group_calls.values():
    allc.update(c)
print("\n== calls missing from Hélix (all processes), with counts ==")
for c, n in allc.most_common():
    if c not in HAVE and c not in ("exited", "killed", "resumed", "restart_syscall"):
        print(f"{c} {n}")

def grep(pattern, limit=40):
    seen = collections.Counter()
    for lines in procs.values():
        for l in lines:
            m = re.search(pattern, l)
            if m:
                seen[m.group(1)] += 1
    for k, n in seen.most_common(limit):
        print(f"{n:6} {k}")

print("\n== socket families ==")
grep(r"socket\((AF_[A-Z0-9]+, [A-Z_|]+(?:, [A-Z_0-9]+)?)")
print("\n== connect / bind addresses ==")
grep(r"(?:connect|bind)\(\d+, (\{sa_family=[^}]+\})")
print("\n== mmap/mprotect with PROT_EXEC and PROT_WRITE ==")
grep(r"((?:mmap|mprotect)\(.*PROT_WRITE\|PROT_EXEC[^)]*\) = [^ ]+)", 10)
grep(r"((?:mmap|mprotect)\(.*PROT_READ\|PROT_WRITE\|PROT_EXEC[^)]*\) = [^ ]+)", 10)
print("\n== ioctl requests ==")
grep(r"ioctl\(\d+, ([A-Z_0-9]+|_IOC\([^)]*\)|0x[0-9a-f]+)")
print("\n== prctl / clone flags ==")
grep(r"(prctl\(PR_[A-Z_]+)")
grep(r"clone3?\(\{?(?:flags=|child_stack=[^,]+, flags=)([A-Z_|]+)")
print("\n== files opened (successfully), by top folder ==")
ok = collections.Counter()
missing = collections.Counter()
for lines in procs.values():
    for l in lines:
        m = re.search(r'open(?:at)?\((?:AT_FDCWD, |\d+, )?"([^"]+)".* = (-?\d+)', l)
        if m:
            parts = m.group(1).split("/")
            key = "/".join(parts[:4])
            (ok if int(m.group(2)) >= 0 else missing)[key] += 1
for k, n in ok.most_common(45):
    print(f"{n:6} {k}")
print("\n== files tried and missing (top) ==")
for k, n in missing.most_common(25):
    print(f"{n:6} {k}")
