#!/usr/bin/env python3
"""Report of the sensor bench (lab/sensor-bench.sh): what each sensor received of the
getppid calls the generator made, and criteria C3-C5 of improvement 2
(docs/fase1.md). Exit 0 when they all pass.

  bench-report.py <bench out dir>
"""
import csv
import sys

C3_UP_TO = 1_000_000  # helix-sensor alone: no loss up to this rate
C4_AT = 100_000  # helix capture with helix-sensor: no loss at this rate
REACHED = 0.95  # a step only shows a rate if the generator got this close to it


def num(v):
    try:
        return float(v)
    except ValueError:
        return None


def main():
    out = sys.argv[1]
    with open(f"{out}/bench.tsv") as f:
        rows = list(csv.DictReader(f, delimiter="\t"))
    for r in rows:
        for k in ("target", "calls", "seconds", "received", "lost_reported", "warned", "sensor_cpu_s"):
            r[k] = num(r[k])
        r["rate"] = r["calls"] / r["seconds"] if r["seconds"] else 0
        if r["received"] is not None:
            r["missing"] = int(r["calls"] - r["received"])
            r["reached"] = not r["target"] or r["rate"] >= REACHED * r["target"]
            r["silent"] = r["missing"] > 0 and not r["warned"]

    print(f"# Sensor bench · {out}\n")
    print("## How much each sensor slows the watched process\n")
    print("Generator flat out, one thread, 5 s.\n")
    print("| Sensor | getppid/s | vs none | sensor CPU (s) |")
    print("|---|---|---|---|")
    base = next((r["rate"] for r in rows if r["mode"] == "overhead" and r["sensor"] == "none"), None)
    for r in (r for r in rows if r["mode"] == "overhead"):
        rel = f"{r['rate'] / base:.0%}" if base else "-"
        cpu = "-" if r["sensor"] == "none" else f"{r['sensor_cpu_s']:.2f}"
        print(f"| {r['sensor']} | {r['rate']:,.0f} | {rel} | {cpu} |")

    for mode, title in (("alone", "The sensor alone, writing to a file"), ("chain", "Through `helix capture`")):
        print(f"\n## {title}\n")
        print("| Sensor | Target/s | Reached/s | Made | Received | Missing | Lost (said) | Silent loss | CPU (s) |")
        print("|---|---|---|---|---|---|---|---|---|")
        for r in (r for r in rows if r["mode"] == mode):
            cpu = "-" if r["sensor_cpu_s"] is None else f"{r['sensor_cpu_s']:.2f}"
            reached = f"{r['rate']:,.0f}" + ("" if r["reached"] else " (not reached)")
            print(f"| {r['sensor']} | {r['target']:,.0f} | {reached} | {r['calls']:,.0f} | {r['received']:,.0f} "
                  f"| {r['missing']:,} | {r['lost_reported']:,.0f} | {'**yes**' if r['silent'] else 'no'} | {cpu} |")

    def core(mode, pred):
        return [r for r in rows if r["mode"] == mode and r["sensor"] == "core" and pred(r)]

    c3 = core("alone", lambda r: r["target"] <= C3_UP_TO)
    c4 = core("chain", lambda r: r["target"] == C4_AT)
    c5 = core("alone", lambda r: True) + core("chain", lambda r: True)
    criteria = [
        (f"C3 · helix-sensor alone loses nothing up to {C3_UP_TO:,}/s (every step reached)",
         bool(c3) and all(r["missing"] == 0 and r["reached"] for r in c3)),
        (f"C4 · helix capture with helix-sensor loses nothing at {C4_AT:,}/s (step reached)",
         bool(c4) and all(r["missing"] == 0 and r["reached"] for r in c4)),
        ("C5 · helix-sensor never loses in silence", bool(c5) and not any(r["silent"] for r in c5)),
    ]
    print("\n## Criteria (helix-sensor; bpftrace is the reference)\n")
    for what, ok in criteria:
        print(f"- [{'PASS' if ok else 'FAIL'}] {what}")
    good = all(ok for _, ok in criteria)
    print(f"\n**C3-C5: {'PASSED' if good else 'FAILED'}**")
    sys.exit(0 if good else 1)


if __name__ == "__main__":
    main()
