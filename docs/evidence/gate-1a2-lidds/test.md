## CVE-2020-23839 · test half · window 200

Learned from 210 recordings, calibrated on 57 (0 attack recordings left out of both); judged 440 recordings, 59 of them attacks. Thresholds [0.7702521, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 246 | 55.91 % | 59 | 100.0 % |
| watch | 85 | 19.32 % | 59 | 100.0 % |
| limit | 2 | 0.45 % | 59 | 100.0 % |
| isolate | 1 | 0.23 % | 0 | 0.0 % |

  [PASS] recordings with a false alarm at limit+: 0.45 % (<= 1.00 %)
  [PASS] recordings with a false alarm at isolate: 0.23 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

## CWE-89-SQL-injection · test half · window 200

Learned from 210 recordings, calibrated on 60 (0 attack recordings left out of both); judged 440 recordings, 62 of them attacks. Thresholds [0.54894006, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 403 | 91.59 % | 62 | 100.0 % |
| watch | 5 | 1.14 % | 62 | 100.0 % |
| limit | 2 | 0.45 % | 62 | 100.0 % |
| isolate | 0 | 0.00 % | 62 | 100.0 % |

  [PASS] recordings with a false alarm at limit+: 0.45 % (<= 1.00 %)
  [PASS] recordings with a false alarm at isolate: 0.00 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

## PHP_CWE-434 · test half · window 200

Learned from 210 recordings, calibrated on 59 (0 attack recordings left out of both); judged 439 recordings, 52 of them attacks. Thresholds [0.53711164, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 409 | 93.17 % | 52 | 100.0 % |
| watch | 2 | 0.46 % | 52 | 100.0 % |
| limit | 1 | 0.23 % | 52 | 100.0 % |
| isolate | 0 | 0.00 % | 52 | 100.0 % |

  [PASS] recordings with a false alarm at limit+: 0.23 % (<= 1.00 %)
  [PASS] recordings with a false alarm at isolate: 0.00 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

**Gate 1a'' (test half): PASSED in every scenario**
