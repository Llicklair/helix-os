## CVE-2020-23839 · dev half · window 200

Learned from 210 recordings, calibrated on 57 (0 attack recordings left out of both); judged 440 recordings, 61 of them attacks. Thresholds [0.7702521, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 254 | 57.73 % | 61 | 100.0 % |
| watch | 106 | 24.09 % | 61 | 100.0 % |
| limit | 4 | 0.91 % | 61 | 100.0 % |
| isolate | 4 | 0.91 % | 0 | 0.0 % |

  [PASS] recordings with a false alarm at limit+: 0.91 % (<= 1.00 %)
  [FAIL] recordings with a false alarm at isolate: 0.91 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

## CWE-89-SQL-injection · dev half · window 200

Learned from 210 recordings, calibrated on 60 (0 attack recordings left out of both); judged 440 recordings, 58 of them attacks. Thresholds [0.54894006, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 392 | 89.09 % | 58 | 100.0 % |
| watch | 2 | 0.45 % | 58 | 100.0 % |
| limit | 1 | 0.23 % | 58 | 100.0 % |
| isolate | 0 | 0.00 % | 58 | 100.0 % |

  [PASS] recordings with a false alarm at limit+: 0.23 % (<= 1.00 %)
  [PASS] recordings with a false alarm at isolate: 0.00 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

## PHP_CWE-434 · dev half · window 200

Learned from 210 recordings, calibrated on 59 (0 attack recordings left out of both); judged 439 recordings, 66 of them attacks. Thresholds [0.53711164, 1.0, 2.0, 4.0] bits/syscall.

| level | false alarms | rate | attacks detected | rate |
|---|---|---|---|---|
| log | 403 | 91.80 % | 66 | 100.0 % |
| watch | 3 | 0.68 % | 66 | 100.0 % |
| limit | 0 | 0.00 % | 66 | 100.0 % |
| isolate | 0 | 0.00 % | 66 | 100.0 % |

  [PASS] recordings with a false alarm at limit+: 0.00 % (<= 1.00 %)
  [PASS] recordings with a false alarm at isolate: 0.00 % (<= 0.25 %)
  [PASS] attack recordings detected at limit+: 100.00 % (>= 90.00 %)

**Gate 1a'' (dev half): NOT PASSED**
