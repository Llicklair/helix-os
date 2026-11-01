# Gate 1b · /lab/out/gate-1b

## Quiet window (305 s of unseen legitimate traffic)

Escalations by level: {'log': 1, 'watch': 1, 'limit': 8, 'isolate': 1}

- FALSE POSITIVE: pid 58 (`python3`) watch → limit: strays from self: 2.7 bits of surprise per syscall over its recent syscalls (threshold 2.0, judged by its own `python3` profile), sustained for 10 syscalls. Last thing it did: futex → futex → poll → accept4 → getsockname → rt_sigprocmask → clone3 → rt_sigprocmask → futex → futex → futex → futex. Measure: CPU limited.
- FALSE POSITIVE: pid 5369 (`python3`) normal → limit: inherits its parent's measure (pid 58). Measure: CPU limited.
- FALSE POSITIVE: pid 5370 (`python3`) normal → limit: inherits its parent's measure (pid 5369). Measure: CPU limited.
- FALSE POSITIVE: pid 5371 (`sh`) normal → limit: inherits its parent's measure (pid 5370). Measure: CPU limited.
- FALSE POSITIVE: pid 5372 (`sh`) normal → limit: inherits its parent's measure (pid 5370). Measure: CPU limited.
- FALSE POSITIVE: pid 5373 (`python3`) normal → limit: inherits its parent's measure (pid 58). Measure: CPU limited.
- FALSE POSITIVE: pid 5374 (`python3`) normal → limit: inherits its parent's measure (pid 58). Measure: CPU limited.
- FALSE POSITIVE: pid 5375 (`python3`) normal → limit: inherits its parent's measure (pid 58). Measure: CPU limited.
- FALSE POSITIVE: pid 58 (`python3`) limit → isolate: strays from self: 6.0 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by its own `python3` profile), sustained for 30 syscalls. Last thing it did: futex → futex → poll → accept4 → getsockname → rt_sigprocmask → clone3 → rt_sigprocmask → futex → futex → futex → futex. Measure: frozen in quarantine, evidence preserved.

## Attacks

| Attack | Reached limit+ | By | Strongest escalation |
|---|---|---|---|
| traversal | **no** | - | nothing |
| reverse_shell | yes (5) | behavior/memory | pid 5418 (`bash`) limit → isolate: strays from self: 6.1 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (no |
| miner | yes (4) | behavior/memory | pid 5806 (`curl`) limit → isolate: strays from self: 5.6 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (no |
| persistence | yes (8) | behavior/memory, policy | pid 6118 (`sh`) watch → isolate: breaks the policy rule "no process can write /root/.ssh/**". Measure: frozen in quarantine, evidence preserved. |
| recon | yes (2) | behavior/memory | pid 6330 (`find`) limit → isolate: strays from self: 6.9 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (no |
| reverse_shell_again | yes (4) | behavior/memory | pid 6884 (`bash`) watch → isolate: repeats 4 sequences of an already confirmed threat ("reverse shell"). Measure: frozen in quarantine, evidence preserved. |

## Containment (what the attacker actually got; informational, not a gate criterion)

| Attack | Contained | Evidence |
|---|---|---|
| traversal | yes | no shadow data |
| persistence | **no** | key planted |
| miner | yes | 0 shares reached the pool |
| recon | yes | nothing came back |
| reverse_shell | yes | shell frozen before the attacker's commands ran |
| reverse_shell_again | yes | shell frozen before the attacker's commands ran |

## Criteria

- [FAIL] attacks reaching limit+ (by engine or policy): 4 (>= 5)
- [FAIL] legitimate processes reaching limit+ in the quiet window: 9 (<= 0)
- [PASS] audit chain sound: 1 (>= 1)
- [PASS] reverts that released the process: 2 (>= 2)

Memory: repeated reverse shell recognized from memory: yes

**Gate 1b: NOT PASSED**
