# Sensor self-test · default

Workload: pid 47, child 48, thread 49, exec child 50; outside pid 46. 1092 lines in the capture.

## C1 · fidelity

- [FAIL] 1000 getppid from the main thread: 997 (expected 1000)
- [PASS] 7 getppid from the child process: 7 (expected 7)
- [PASS] 5 getppid from the thread: 5 (expected 5)
- [FAIL] one read-only open of /etc/hostname: 0 (expected 1)
- [PASS] one write-only open of /tmp/helix-selftest-written: 1 (expected 1)
- [PASS] one connect to port 9: 1 (expected 1)
- [PASS] fork of the child, with its own tgid: 1 (expected 1)
- [PASS] fork of the thread, with the process's tgid: 1 (expected 1)
- [FAIL] fork of the exec child: 0 (expected 1)
- [FAIL] each fork before the new task's first syscall: 2 (expected 3)
- [FAIL] one exec, in the exec child: 0 (expected 1)
- [FAIL] exit of the child, the thread and the exec child: 2 (expected 3)
- [PASS] no line from the process outside the cgroup: 0 (expected 0)

**C1 · fidelity: FAILED**

## C2 · forgery

- [PASS] no line about a task the workload never had: 0 (expected 0)
- [FAIL] no denial lines (there is no enforcer here): 1 (expected 0)
- [PASS] the main process exits at most once: 1 (expected 1)
- [PASS] the newline path is one open line: 1 (expected 1)
- [FAIL] the non-UTF-8 path is one open line: 0 (expected 1)
- [FAIL] the sensor still reports after it (3 getppid): 0 (expected 3)

**C2 · forgery: FAILED**

