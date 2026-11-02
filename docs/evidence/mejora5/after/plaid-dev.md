**PLAID · half `dev`** · calibration Separate · order 6 · window 50 · evidence [1, 1, 10, 30] · thresholds [1.15, 1.77, 3.38, 4.73] bits/syscall

573 normal processes · 573 attack processes in 573 runs · trace AUC 0.911

| Level | Normal processes | Attack processes | Attack runs | Median latency (syscalls) |
|---|---|---|---|---|
| log | 5.93 % (34) | 38.4 % | 38 % (220/573) | 32 |
| watch | 2.09 % (12) | 30.4 % | 30 % (174/573) | 16 |
| limit | 0.35 % (2) | 26.7 % | 27 % (153/573) | 53 |
| isolate | 0.00 % (0) | 9.2 % | 9 % (53/573) | 212 |

Attack runs reaching limit+, per kind: PLAID 153/573

  [PASS] normal processes reaching limit+: 0.35 % (<= 1.00 %)
  [PASS] normal processes reaching isolate: 0.00 % (<= 0.25 %)
  [FAIL] attack runs reaching limit+: 26.70 % (>= 90.00 %)
