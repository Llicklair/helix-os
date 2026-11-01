# helix eval adfa-explore (dev half only; thresholds = dev-normal quantiles)

order 3
| statistic | trace AUC | attack procs @1% | runs @1% | attack procs @0.25% | runs @0.25% | caught procs per caught run @0.25% |
|---|---|---|---|---|---|---|
| mean surprise (offline) | 0.834 | 17.4 % | 30/30 | 7.1 % | 21/30 | median 1 |
| max window 20 | 0.655 | 12.4 % | 30/30 | 0.0 % | 0/30 | median 0 |
| max window 200 | 0.768 | 12.4 % | 30/30 | 8.4 % | 25/30 | median 1 |
| running mean m=50 | 0.824 | 14.2 % | 30/30 | 7.1 % | 22/30 | median 1 |
| hybrid w=200 m=25 | 0.803 | 12.9 % | 30/30 | 1.3 % | 5/30 | median 1 |
| hybrid w=200 m=50 | 0.801 | 12.9 % | 30/30 | 6.3 % | 18/30 | median 1 |
| hybrid w=500 m=50 | 0.813 | 13.7 % | 30/30 | 4.0 % | 10/30 | median 2 |
| hybrid w=1000 m=50 | 0.819 | 14.2 % | 30/30 | 7.1 % | 22/30 | median 1 |
| hybrid w=500 m=100 | 0.806 | 12.7 % | 30/30 | 7.1 % | 22/30 | median 1 |
| hybrid w=1000 m=100 | 0.811 | 12.7 % | 30/30 | 7.4 % | 23/30 | median 1 |

order 4
| statistic | trace AUC | attack procs @1% | runs @1% | attack procs @0.25% | runs @0.25% | caught procs per caught run @0.25% |
|---|---|---|---|---|---|---|
| mean surprise (offline) | 0.842 | 16.1 % | 30/30 | 9.2 % | 27/30 | median 1 |
| max window 20 | 0.653 | 13.2 % | 30/30 | 0.0 % | 0/30 | median 0 |
| max window 200 | 0.800 | 13.7 % | 30/30 | 10.0 % | 29/30 | median 1 |
| running mean m=50 | 0.833 | 14.2 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=200 m=25 | 0.818 | 14.0 % | 30/30 | 1.8 % | 6/30 | median 1 |
| hybrid w=200 m=50 | 0.816 | 14.0 % | 30/30 | 6.6 % | 19/30 | median 1 |
| hybrid w=500 m=50 | 0.827 | 14.2 % | 30/30 | 7.4 % | 22/30 | median 1 |
| hybrid w=1000 m=50 | 0.831 | 14.2 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=500 m=100 | 0.822 | 13.7 % | 30/30 | 8.4 % | 26/30 | median 1 |
| hybrid w=1000 m=100 | 0.826 | 13.5 % | 30/30 | 9.0 % | 26/30 | median 1 |

order 5
| statistic | trace AUC | attack procs @1% | runs @1% | attack procs @0.25% | runs @0.25% | caught procs per caught run @0.25% |
|---|---|---|---|---|---|---|
| mean surprise (offline) | 0.843 | 15.6 % | 30/30 | 8.7 % | 27/30 | median 1 |
| max window 20 | 0.649 | 14.2 % | 30/30 | 0.0 % | 0/30 | median 0 |
| max window 200 | 0.807 | 13.5 % | 30/30 | 10.3 % | 29/30 | median 1 |
| running mean m=50 | 0.833 | 14.0 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=200 m=25 | 0.819 | 12.9 % | 30/30 | 1.8 % | 6/30 | median 1 |
| hybrid w=200 m=50 | 0.819 | 14.0 % | 30/30 | 6.9 % | 20/30 | median 1 |
| hybrid w=500 m=50 | 0.827 | 13.7 % | 30/30 | 8.7 % | 27/30 | median 1 |
| hybrid w=1000 m=50 | 0.831 | 13.7 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=500 m=100 | 0.826 | 12.9 % | 30/30 | 8.4 % | 26/30 | median 1 |
| hybrid w=1000 m=100 | 0.830 | 12.7 % | 30/30 | 9.2 % | 26/30 | median 1 |

order 6
| statistic | trace AUC | attack procs @1% | runs @1% | attack procs @0.25% | runs @0.25% | caught procs per caught run @0.25% |
|---|---|---|---|---|---|---|
| mean surprise (offline) | 0.847 | 15.3 % | 30/30 | 7.7 % | 23/30 | median 1 |
| max window 20 | 0.649 | 14.2 % | 30/30 | 0.0 % | 0/30 | median 0 |
| max window 200 | 0.811 | 13.7 % | 30/30 | 9.8 % | 29/30 | median 1 |
| running mean m=50 | 0.836 | 13.2 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=200 m=25 | 0.822 | 12.9 % | 30/30 | 2.1 % | 6/30 | median 1 |
| hybrid w=200 m=50 | 0.823 | 12.7 % | 30/30 | 6.9 % | 20/30 | median 1 |
| hybrid w=500 m=50 | 0.830 | 14.0 % | 30/30 | 8.7 % | 27/30 | median 1 |
| hybrid w=1000 m=50 | 0.834 | 13.2 % | 30/30 | 9.5 % | 28/30 | median 1 |
| hybrid w=500 m=100 | 0.828 | 12.9 % | 30/30 | 8.4 % | 26/30 | median 1 |
| hybrid w=1000 m=100 | 0.832 | 12.9 % | 30/30 | 9.0 % | 26/30 | median 1 |

