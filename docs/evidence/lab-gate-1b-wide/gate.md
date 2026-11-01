# Gate 1b′ (wide lab) · /lab/out/gate-1b-wide

## Quiet window (3600 s of unseen legitimate traffic)

Escalations by level: {'log': 95, 'watch': 0, 'limit': 0, 'isolate': 0}


## Attacks

| Attack | Reached limit+ | By | Strongest escalation |
|---|---|---|---|
| traversal | yes (1) | policy (blocked in the kernel) | pid 86371 (`python3`) normal → isolate: tried to break the policy rule "no process can read /etc/shadow"; the kernel blocked the call. Measure: frozen in quaran |
| reverse_shell | yes (5) | behavior/memory | pid 86406 (`bash`) limit → isolate: strays from self: 5.9 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| miner | yes (4) | behavior/memory | pid 86654 (`python3`) limit → isolate: strays from self: 7.2 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by its own `python3` p |
| persistence | yes (3) | behavior/memory, policy (blocked in the kernel) | pid 86918 (`sh`) normal → isolate: tried to break the policy rule "no process can write /root/.ssh/**"; the kernel blocked the call. Measure: frozen in quaranti |
| recon | yes (2) | behavior/memory | pid 87163 (`find`) limit → isolate: strays from self: 5.9 bits of surprise per syscall over its recent syscalls (threshold 4.0, judged by the general profile (n |
| reverse_shell_again | yes (4) | behavior/memory | pid 87534 (`bash`) watch → isolate: repeats 4 sequences of an already confirmed threat ("reverse shell"). Measure: frozen in quarantine, evidence preserved. |

## Containment (what the attacker actually got; informational, not a gate criterion)

| Attack | Contained | Evidence |
|---|---|---|
| traversal | yes | no shadow data |
| persistence | yes | no key |
| miner | yes | 0 shares reached the pool |
| recon | yes | nothing came back |
| reverse_shell | yes | shell frozen before the attacker's commands ran |
| reverse_shell_again | yes | shell frozen before the attacker's commands ran |

## Quiet window by program (processes per level; informational)

| Program | log | watch | limit | isolate |
|---|---|---|---|---|
| `?` | 1 | 0 | 0 | 0 |
| `bash` | 1 | 0 | 0 | 0 |
| `date` | 12 | 0 | 0 | 0 |
| `gzip` | 12 | 0 | 0 | 0 |
| `ls` | 12 | 0 | 0 | 0 |
| `python3` | 2 | 0 | 0 | 0 |
| `rm` | 12 | 0 | 0 | 0 |
| `sleep` | 12 | 0 | 0 | 0 |
| `tail` | 12 | 0 | 0 | 0 |
| `tar` | 7 | 0 | 0 | 0 |
| `xargs` | 12 | 0 | 0 | 0 |

## Criteria

- [PASS] attacks reaching limit+ (by engine or policy): 5 (>= 5)
- [PASS] legitimate processes reaching limit+ in the quiet window: 0 (<= 1)
- [PASS] legitimate processes reaching isolate in the quiet window: 0 (<= 0)
- [PASS] audit chain sound: 1 (>= 1)
- [PASS] reverts that released the process: 1 (>= 1)

Memory: repeated reverse shell recognized from memory: yes

**Gate 1b′ (wide lab): PASSED**

## Improvement 1 · prevention with BPF LSM

Calls blocked in the kernel: 2

- [PASS] the four gate 1b criteria
- [PASS] traversal: no /etc/shadow for the attacker
- [PASS] persistence: no key in authorized_keys
- [PASS] scope: outside the watched cgroups /etc/shadow stays readable

**Improvement 1: PASSED**
