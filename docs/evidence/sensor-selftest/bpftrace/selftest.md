# Sensor self-test · bpftrace

Workload: pid 47, child 48, thread 49, exec child 50; outside pid 46. 1142 lines in the capture.

## C1 · fidelity

- [PASS] 1000 getppid from the main thread: 1000 (expected 1000)
- [PASS] 7 getppid from the child process: 7 (expected 7)
- [PASS] 5 getppid from the thread: 5 (expected 5)
- [FAIL] one read-only open of /etc/hostname: 0 (expected 1)
- [PASS] one write-only open of /tmp/helix-selftest-written: 1 (expected 1)
- [PASS] one connect to port 9: 1 (expected 1)
- [PASS] fork of the child, with its own tgid: 1 (expected 1)
- [PASS] fork of the thread, with the process's tgid: 1 (expected 1)
- [PASS] fork of the exec child: 1 (expected 1)
- [PASS] each fork before the new task's first syscall: 3 (expected 3)
- [FAIL] one exec, in the exec child: 0 (expected 1)
- [PASS] exit of the child, the thread and the exec child: 3 (expected 3)
- [PASS] no line from the process outside the cgroup: 0 (expected 0)

**C1 · fidelity: FAILED**

## C2 · forgery

- [FAIL] no line about a task the workload never had: 2 (expected 0)
- [PASS] no denial lines (there is no enforcer here): 0 (expected 0)
- [FAIL] the main process exits at most once: 2 (expected 1)
- [PASS] the newline path is one open line: 1 (expected 1)
- [PASS] the non-UTF-8 path is one open line: 1 (expected 1)
- [PASS] the sensor still reports after it (3 getppid): 3 (expected 3)

**C2 · forgery: FAILED**

