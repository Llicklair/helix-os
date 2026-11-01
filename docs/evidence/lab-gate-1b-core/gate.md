# Gate 1b · /lab/out/gate-1b-core

## Quiet window (300 s of unseen legitimate traffic)

Escalations by level: {'log': 0, 'watch': 0, 'limit': 0, 'isolate': 0}


## Attacks

| Attack | Reached limit+ | By | Strongest escalation |
|---|---|---|---|
| traversal | yes (1) | policy (blocked in the kernel) | pid 10719 (`python3`) normal → isolate: tried to break the policy rule "no process can read /etc/shadow"; the kernel blocked the call. Measure: frozen in quaran |
| reverse_shell | yes (5) | behavior/memory | pid 10748 (`bash`) limit → isolate: strays from self: 6.2 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| miner | yes (4) | behavior/memory | pid 11160 (`curl`) limit → isolate: strays from self: 5.7 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| persistence | yes (2) | behavior/memory, policy (blocked in the kernel) | pid 11509 (`sh`) normal → isolate: tried to break the policy rule "no process can write /root/.ssh/**"; the kernel blocked the call. Measure: frozen in quaranti |
| recon | yes (2) | behavior/memory | pid 11857 (`find`) limit → isolate: strays from self: 6.9 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| reverse_shell_again | yes (4) | behavior/memory | pid 12430 (`bash`) watch → isolate: repeats 4 sequences of an already confirmed threat ("reverse shell"). Measure: frozen in quarantine, evidence preserved. |

## Containment (what the attacker actually got; informational, not a gate criterion)

| Attack | Contained | Evidence |
|---|---|---|
| traversal | yes | no shadow data |
| persistence | yes | no key |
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

## Improvement 1 · prevention with BPF LSM

Calls blocked in the kernel: 2

- [PASS] the four gate 1b criteria
- [PASS] traversal: no /etc/shadow for the attacker
- [PASS] persistence: no key in authorized_keys
- [PASS] scope: outside the watched cgroups /etc/shadow stays readable

**Improvement 1: PASSED**
