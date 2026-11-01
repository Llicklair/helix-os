# Sensor bench · /lab/out/bench

## How much each sensor slows the watched process

Generator flat out, one thread, 5 s.

| Sensor | getppid/s | vs none | sensor CPU (s) |
|---|---|---|---|
| none | 1,574,451 | 100% | - |
| core | 1,204,941 | 77% | 1.00 |
| bpftrace | 1,278,669 | 81% | 6.13 |

## The sensor alone, writing to a file

| Sensor | Target/s | Reached/s | Made | Received | Missing | Lost (said) | Silent loss | CPU (s) |
|---|---|---|---|---|---|---|---|---|
| core | 10,000 | 10,000 | 99,996 | 99,996 | 0 | 0 | no | 0.11 |
| core | 30,000 | 30,000 | 299,996 | 299,996 | 0 | 0 | no | 0.13 |
| core | 100,000 | 99,999 | 999,992 | 999,992 | 0 | 0 | no | 0.16 |
| core | 300,000 | 300,000 | 2,999,996 | 2,999,996 | 0 | 0 | no | 0.21 |
| core | 1,000,000 | 1,000,000 | 9,999,996 | 9,999,996 | 0 | 0 | no | 0.47 |
| core | 3,000,000 | 2,999,996 | 29,999,963 | 29,999,963 | 0 | 0 | no | 7.10 |
| bpftrace | 10,000 | 10,000 | 99,996 | 99,996 | 0 | 0 | no | 3.24 |
| bpftrace | 30,000 | 30,000 | 299,996 | 299,996 | 0 | 0 | no | 4.51 |
| bpftrace | 100,000 | 100,000 | 999,996 | 999,996 | 0 | 0 | no | 7.08 |
| bpftrace | 300,000 | 300,000 | 2,999,995 | 2,999,995 | 0 | 0 | no | 10.88 |
| bpftrace | 1,000,000 | 1,000,000 | 9,999,996 | 3,449,500 | 6,550,496 | 6,550,503 | no | 11.24 |
| bpftrace | 3,000,000 | 2,999,698 | 29,999,976 | 3,141,011 | 26,858,965 | 26,858,977 | no | 11.22 |

## Through `helix capture`

| Sensor | Target/s | Reached/s | Made | Received | Missing | Lost (said) | Silent loss | CPU (s) |
|---|---|---|---|---|---|---|---|---|
| core | 10,000 | 10,000 | 99,996 | 99,996 | 0 | 0 | no | - |
| core | 30,000 | 30,000 | 299,996 | 299,996 | 0 | 0 | no | - |
| core | 100,000 | 100,000 | 999,996 | 999,996 | 0 | 0 | no | - |
| core | 300,000 | 300,000 | 2,999,996 | 2,999,996 | 0 | 0 | no | - |
| bpftrace | 10,000 | 10,000 | 99,996 | 99,996 | 0 | 0 | no | - |
| bpftrace | 30,000 | 30,000 | 299,996 | 299,996 | 0 | 0 | no | - |
| bpftrace | 100,000 | 99,990 | 999,996 | 999,996 | 0 | 0 | no | - |
| bpftrace | 300,000 | 299,970 | 2,999,996 | 2,999,996 | 0 | 0 | no | - |

## Criteria (helix-sensor; bpftrace is the reference)

- [PASS] C3 · helix-sensor alone loses nothing up to 1,000,000/s (every step reached)
- [PASS] C4 · helix capture with helix-sensor loses nothing at 100,000/s (step reached)
- [PASS] C5 · helix-sensor never loses in silence

**C3-C5: PASSED**
