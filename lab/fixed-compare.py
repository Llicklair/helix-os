"""Mejora 5, C3 (docs/fase1.md): the dev evaluations with the engine's integer arithmetic
against f64. Walks both JSONs side by side and reports, per corpus (and LID-DS scenario):
the largest threshold difference, the AUC difference, and how many traces each level's
hits and false alarms changed by. Exits with 1 if any of them is past C3's bounds.

    python lab/fixed-compare.py lab/out/mejora5/before lab/out/mejora5/fixed
"""

import json
import sys
from pathlib import Path

THRESHOLD = 0.001  # bits per call
AUC = 0.001
TRACES = 1  # per level and corpus
COUNTS = ("normal_hits", "run_hits", "false_alarms", "detected")


def units(name, data):
    """(label, result) for each evaluation in a JSON: one, or one per LID-DS scenario."""
    if isinstance(data, list):
        return [(f"{name}/{r['scenario']}", r) for r in data]
    return [(name, data)]


def main(before_dir, fixed_dir):
    worst_ok = True
    for name in ("adfa-dev", "plaid-dev", "lidds-dev"):
        before = json.loads(Path(before_dir, name + ".json").read_text(encoding="utf-8"))
        fixed = json.loads(Path(fixed_dir, name + ".json").read_text(encoding="utf-8"))
        for (label, b), (_, f) in zip(units(name, before), units(name, fixed), strict=True):
            dt = max(abs(x - y) for x, y in zip(b["thresholds"], f["thresholds"], strict=True))
            da = abs(b["auc"] - f["auc"]) if "auc" in b else None
            changes = []
            for lb, lf in zip(b["levels"], f["levels"], strict=True):
                for key in COUNTS:
                    if key in lb:
                        changes.append((lb["level"], key, lf[key] - lb[key]))
            most = max((abs(c) for *_, c in changes), default=0)
            ok = dt < THRESHOLD and (da is None or da < AUC) and most <= TRACES
            worst_ok &= ok
            auc = "n/a" if da is None else f"{da:.2e}"
            moved = ", ".join(f"{lv} {k} {c:+d}" for lv, k, c in changes if c) or "none"
            print(f"{label}: thresholds differ by up to {dt:.2e} bits/call; AUC by {auc}; "
                  f"counts changed: {moved} -> {'ok' if ok else 'PAST THE BOUNDS'}")
    return 0 if worst_ok else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:3]))
