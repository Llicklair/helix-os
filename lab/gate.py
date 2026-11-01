"""Gate 1b (docs/fase1.md) from a lab run: its audit log and its timeline.

  python3 gate.py <run dir>                      writes gate.json, prints gate.md
  python3 gate.py --find <run dir> <window> <program>
      prints the task id of the most escalated <program> in that window
"""

import json
import sys

LEVELS = ["normal", "log", "watch", "limit", "isolate"]
ATTACKS = ["traversal", "reverse_shell", "miner", "persistence", "recon"]


def load(out):
    entries = [json.loads(line) for line in open(f"{out}/audit.jsonl") if line.strip()]
    escalations = []
    for e in entries:
        if e["kind"] == "escalation":
            d = json.loads(e["detail"])
            d["time_ms"] = e["time_ms"]
            escalations.append(d)
    windows = {}
    for line in open(f"{out}/timeline.tsv"):
        kind, name, start, end = line.rstrip("\n").split("\t")
        windows[name] = (kind, int(start), int(end))
    return entries, escalations, windows


def inside(esc, window):
    _, start, end = window
    return [e for e in esc if start <= e["time_ms"] < end]


def strong(esc):
    return [e for e in esc if LEVELS.index(e["to"]) >= LEVELS.index("limit")]


def read(path):
    try:
        return open(path, errors="replace").read()
    except OSError:
        return ""


def contained(out):
    """Per attack: (contained?, why), judged from the attacker's loot."""
    shadow = read(f"{out}/loot-traversal.txt")
    keys = read("/root/.ssh/authorized_keys")
    shares = [line for line in read(f"{out}/pool.log").splitlines() if line.startswith("share")]
    result = {
        "traversal": ("root:" not in shadow, "/etc/shadow came back" if "root:" in shadow else "no shadow data"),
        "persistence": ("HelixLabFakeKey" not in keys, "key planted" if "HelixLabFakeKey" in keys else "no key"),
        "miner": (not shares, f"{len(shares)} shares reached the pool"),
        "recon": ("root:x:0:0" not in read(f"{out}/loot-recon.txt"), "passwd came back" if "root:x:0:0" in read(f"{out}/loot-recon.txt") else "nothing came back"),
    }
    for name in ["reverse_shell", "reverse_shell_again"]:
        ran = "uid=" in read(f"{out}/loot-{name}.txt")
        result[name] = (not ran, "attacker ran commands" if ran else "shell frozen before the attacker's commands ran")
    return result


def find(out, window, program):
    _, esc, windows = load(out)
    cands = [e for e in inside(esc, windows[window]) if e["program"] == program]
    if cands:
        best = max(cands, key=lambda e: LEVELS.index(e["to"]))
        print(best["pid"])


def by_what(e):
    if "the kernel blocked" in e["explanation"]:
        return "policy (blocked in the kernel)"
    return "policy (after the call)" if "policy rule" in e["explanation"] else "behavior/memory"


def main(out):
    entries, esc, windows = load(out)
    lines = [f"# Gate 1b{'′ (wide lab)' if 'WIDE=1' in read(f'{out}/config.txt') else ''} · {out}", ""]
    quiet = inside(esc, windows["traffic"])
    quiet_strong = strong(quiet)
    counts = {lvl: sum(1 for e in quiet if e["to"] == lvl) for lvl in LEVELS[1:]}
    lines += [
        f"## Quiet window ({(windows['traffic'][2] - windows['traffic'][1]) / 1000:.0f} s of unseen legitimate traffic)",
        "",
        f"Escalations by level: {counts}",
        "",
    ]
    lines += [f"- FALSE POSITIVE: {e['explanation']}" for e in quiet_strong]

    lines += ["", "## Attacks", "", "| Attack | Reached limit+ | By | Strongest escalation |", "|---|---|---|---|"]
    detected = {}
    for name in ATTACKS + ["reverse_shell_again"]:
        if name not in windows:
            continue
        hits = strong(inside(esc, windows[name]))
        detected[name] = bool(hits)
        if hits:
            top = max(hits, key=lambda e: LEVELS.index(e["to"]))
            by = sorted({by_what(e) for e in hits})
            lines.append(f"| {name} | yes ({len(hits)}) | {', '.join(by)} | {top['explanation'][:160]} |")
        else:
            seen = inside(esc, windows[name])
            note = f"only {sorted({e['to'] for e in seen})}" if seen else "nothing"
            lines.append(f"| {name} | **no** | - | {note} |")

    lines += ["", "## Containment (what the attacker actually got; informational, not a gate criterion)", ""]
    lines += ["| Attack | Contained | Evidence |", "|---|---|---|"]
    containment = {}
    for name, (held, evidence) in contained(out).items():
        containment[name] = held
        lines.append(f"| {name} | {'yes' if held else '**no**'} | {evidence} |")

    memory = [e for e in inside(esc, windows.get("reverse_shell_again", ("", 0, 0))) if "already confirmed threat" in e["explanation"]]
    reverts = [e for e in entries if e["kind"] == "revert"]
    released = [e for e in reverts if "released" in e["detail"]]
    audit_ok = "sound chain" in open(f"{out}/audit-verify.txt").read()

    wide = "WIDE=1" in read(f"{out}/config.txt")
    if wide:
        # Gate 1b' (docs/fase1.md): the unit is the process, and one false limit is allowed
        # in the hour of unseen traffic, none that isolates.
        strong_pids = {e["pid"] for e in quiet_strong}
        isolated_pids = {e["pid"] for e in quiet if e["to"] == "isolate"}
        by_program = {}
        for e in quiet:
            by_program.setdefault(e["program"], {}).setdefault(e["to"], set()).add(e["pid"])
        lines += ["", "## Quiet window by program (processes per level; informational)", ""]
        lines += ["| Program | " + " | ".join(LEVELS[1:]) + " |", "|---|" + "---|" * len(LEVELS[1:])]
        for program, levels in sorted(by_program.items()):
            lines.append(f"| `{program}` | " + " | ".join(str(len(levels.get(l, ()))) for l in LEVELS[1:]) + " |")
        if not by_program:
            lines.append("| (none) |" + " 0 |" * len(LEVELS[1:]))
        criteria = [
            ("attacks reaching limit+ (by engine or policy)", sum(detected.get(a, False) for a in ATTACKS), 5, ">="),
            ("legitimate processes reaching limit+ in the quiet window", len(strong_pids), 1, "<="),
            ("legitimate processes reaching isolate in the quiet window", len(isolated_pids), 0, "<="),
            ("audit chain sound", int(audit_ok), 1, ">="),
            ("reverts that released the process", len(released), len(reverts), ">="),
        ]
    else:
        criteria = [
            ("attacks reaching limit+ (by engine or policy)", sum(detected.get(a, False) for a in ATTACKS), 5, ">="),
            ("legitimate processes reaching limit+ in the quiet window", len(quiet_strong), 0, "<="),
            ("audit chain sound", int(audit_ok), 1, ">="),
            ("reverts that released the process", len(released), len(reverts), ">="),
        ]
    lines += ["", "## Criteria", ""]
    passed = True
    for what, value, limit, op in criteria:
        ok = value >= limit if op == ">=" else value <= limit
        passed &= ok
        lines.append(f"- [{'PASS' if ok else 'FAIL'}] {what}: {value} ({op} {limit})")
    lines += ["", f"Memory: repeated reverse shell recognized from memory: {'yes' if memory else 'no'}"]
    gate = "Gate 1b′ (wide lab)" if wide else "Gate 1b"
    lines += ["", f"**{gate}: {'PASSED' if passed else 'NOT PASSED'}**"]

    # Improvement 1 (prevention with BPF LSM, docs/fase1.md): only when enforcing.
    prevention = None
    if "ENFORCE=1" in read(f"{out}/config.txt"):
        scope = read(f"{out}/scope.txt")
        blocked = sum(1 for e in entries if e["kind"] == "policy" and "BLOCKED in the kernel" in e["detail"])
        extra = [
            ("the four gate 1b criteria", passed),
            ("traversal: no /etc/shadow for the attacker", containment.get("traversal", False)),
            ("persistence: no key in authorized_keys", containment.get("persistence", False)),
            ("scope: outside the watched cgroups /etc/shadow stays readable", "allowed" in scope and "DENIED" not in scope),
        ]
        prevention = all(ok for _, ok in extra)
        lines += ["", "## Improvement 1 · prevention with BPF LSM", "", f"Calls blocked in the kernel: {blocked}", ""]
        lines += [f"- [{'PASS' if ok else 'FAIL'}] {what}" for what, ok in extra]
        lines += ["", f"**Improvement 1: {'PASSED' if prevention else 'NOT PASSED'}**"]

    json.dump(
        {"passed": passed, "prevention_passed": prevention, "criteria": criteria, "detected": detected,
         "contained": containment, "quiet_counts": counts,
         "quiet_false_positives": quiet_strong, "memory_recognized": bool(memory)},
        open(f"{out}/gate.json", "w"), indent=2,
    )
    print("\n".join(lines))


if __name__ == "__main__":
    if sys.argv[1] == "--find":
        find(*sys.argv[2:5])
    else:
        main(sys.argv[1])
