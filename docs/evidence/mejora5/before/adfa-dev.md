**ADFA-LD · half `dev`** · calibration DevNormals · order 6 · window 200 · evidence [1, 1, 10, 30] · thresholds [6.5, 7.65, 9.07, 11.74] bits/syscall

2186 normal processes · 379 attack processes in 30 runs · trace AUC 0.811

| Level | Normal processes | Attack processes | Attack runs | Median latency (syscalls) |
|---|---|---|---|---|
| log | 4.99 % (109) | 28.0 % | 100 % (30/30) | 123 |
| watch | 1.97 % (43) | 18.7 % | 100 % (30/30) | 146 |
| limit | 0.46 % (10) | 10.8 % | 100 % (30/30) | 184 |
| isolate | 0.09 % (2) | 0.8 % | 10 % (3/30) | 343 |

Attack runs reaching limit+, per kind: Adduser 5/5 · Hydra_FTP 5/5 · Hydra_SSH 5/5 · Java_Meterpreter 5/5 · Meterpreter 5/5 · Web_Shell 5/5

  [PASS] normal processes reaching limit+: 0.46 % (<= 1.00 %)
  [PASS] normal processes reaching isolate: 0.09 % (<= 0.25 %)
  [PASS] attack runs reaching limit+: 100.00 % (>= 90.00 %)
