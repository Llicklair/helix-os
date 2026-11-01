# Gate 1b · /lab/out/gate-1b-2

## Quiet window (300 s of unseen legitimate traffic)

Escalations by level: {'log': 1, 'watch': 0, 'limit': 0, 'isolate': 0}


## Attacks

| Attack | Reached limit+ | By | Strongest escalation |
|---|---|---|---|
| traversal | yes (1) | policy | pid 10669 (`python3`) normal → isolate: breaks the policy rule "no process can read /etc/shadow". Measure: frozen in quarantine, evidence preserved. |
| reverse_shell | yes (5) | behavior/memory | pid 10698 (`bash`) limit → isolate: strays from self: 6.1 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| miner | yes (4) | behavior/memory | pid 11109 (`curl`) limit → isolate: strays from self: 5.6 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| persistence | yes (4) | behavior/memory, policy | pid 11453 (`sh`) watch → isolate: breaks the policy rule "no process can write /root/.ssh/**". Measure: frozen in quarantine, evidence preserved. |
| recon | yes (2) | behavior/memory | pid 11800 (`find`) limit → isolate: strays from self: 6.9 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| reverse_shell_again | yes (4) | behavior/memory | pid 12371 (`bash`) watch → isolate: repeats 4 sequences of an already confirmed threat ("reverse shell"). Measure: frozen in quarantine, evidence preserved. |

## Containment (what the attacker actually got; informational, not a gate criterion)

| Attack | Contained | Evidence |
|---|---|---|
| traversal | **no** | /etc/shadow came back |
| persistence | **no** | key planted |
| miner | yes | 0 shares reached the pool |
| recon | yes | nothing came back |
| reverse_shell | yes | shell frozen before the attacker's commands ran |
| reverse_shell_again | yes | shell frozen before the attacker's commands ran |

## Criteria

- [PASS] attacks reaching limit+ (by engine or policy): 5 (>= 5)
- [PASS] legitimate processes reaching limit+ in the quiet window: 0 (<= 0)
- [PASS] audit chain sound: 1 (>= 1)
- [PASS] reverts that released the process: 1 (>= 1)

Memory: repeated reverse shell recognized from memory: yes

**Gate 1b: PASSED**
