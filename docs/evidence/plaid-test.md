**PLAID · half `test`** · calibration Separate · order 6 · window 50 · evidence [1, 1, 10, 30] · thresholds [1.15, 1.77, 3.38, 4.73] bits/syscall

572 normal processes · 572 attack processes in 572 runs · trace AUC 0.926

| Level | Normal processes | Attack processes | Attack runs | Median latency (syscalls) |
|---|---|---|---|---|
| log | 5.07 % (29) | 34.3 % | 34 % (196/572) | 13 |
| watch | 2.62 % (15) | 26.6 % | 27 % (152/572) | 16 |
| limit | 0.35 % (2) | 21.5 % | 22 % (123/572) | 53 |
| isolate | 0.00 % (0) | 9.1 % | 9 % (52/572) | 212 |

Attack runs reaching limit+, per kind: PLAID 123/572

  [PASS] normal processes reaching limit+: 0.35 % (<= 1.00 %)
  [PASS] normal processes reaching isolate: 0.00 % (<= 0.25 %)
  [FAIL] attack runs reaching limit+: 21.50 % (>= 90.00 %)
