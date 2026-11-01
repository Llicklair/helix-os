**Half `dev`** · calibration TrainingCv · order 6 · window 20 · evidence [1, 1, 10, 30] · thresholds [8.69, 10.63, 17.32, 27.66] bits/syscall

2186 normal processes · 379 attack processes in 30 runs · trace AUC 0.649

| Level | Normal processes | Attack processes | Attack runs | Median latency (syscalls) |
|---|---|---|---|---|
| log | 34.13 % (746) | 38.8 % | 100 % (30/30) | 16 |
| watch | 3.02 % (66) | 24.5 % | 100 % (30/30) | 19 |
| limit | 0.37 % (8) | 0.0 % | 0 % (0/30) | - |
| isolate | 0.00 % (0) | 0.0 % | 0 % (0/30) | - |

Attack runs reaching limit+, per kind: Adduser 0/5 · Hydra_FTP 0/5 · Hydra_SSH 0/5 · Java_Meterpreter 0/5 · Meterpreter 0/5 · Web_Shell 0/5

  [PASS] normal processes reaching limit+: 0.37 % (<= 1.00 %)
  [PASS] normal processes reaching isolate: 0.00 % (<= 0.25 %)
  [FAIL] attack runs reaching limit+: 0.00 % (>= 90.00 %)
