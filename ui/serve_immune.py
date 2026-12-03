"""N14.6 (docs/nucleo.md): the immune system of Hélix's own kernel, for the desktop.

On Hélix Live, /state was what `helix watch` wrote (its status and audit log). On Hélix's own
kernel the immune system is the kernel's, and what it says is in /proc/helix:
  immune   `linux MODE`, `helix MODE`, `learn STATE SECONDS_LEFT`, `kept PERSONALITY CALLS [full]`,
           `said SEQ MS ID WHAT PROGRAM TEXT` (the last escalations and the law's blocks, in the
           kernel's words) and `level ID NAME LEVEL` (the highest level each task was taken to)
  law      `blocks N` and its rules
  tasks    each task with its system calls
This gives the page the same shape: learning (the first boot, learning.rs) or watching, with its
counters, who is escalated, and an audit list whose texts are the kernel's. It reads; it never
changes the immune system (R3: only a person relaxes a measure, at their console).
"""

import time

import serve_system

# learning.rs, LEARN_SECS: the seconds of a person's use the first boot learns.
LEARN_SECS = 120
LEVELS = ("log", "watch", "limit", "isolate")


def parse_immune(text):
    modes, learn, kept, said, levels = {}, None, {}, [], []
    for line in text.splitlines():
        w = line.split(" ")
        if not w or line.startswith("#"):
            continue
        if w[0] in ("linux", "helix") and len(w) == 2:
            modes[w[0]] = w[1]
        elif w[0] == "learn" and len(w) >= 3:
            learn = {"state": w[1], "left": int(w[2]) if w[2].isdigit() else 0}
        elif w[0] == "kept" and len(w) >= 3 and w[2].isdigit():
            kept[w[1]] = {"calls": int(w[2]), "full": "full" in w[3:]}
        elif w[0] == "said" and len(w) >= 7 and w[1].isdigit() and w[2].isdigit() and w[3].isdigit():
            said.append({"seq": int(w[1]), "ms": int(w[2]), "id": int(w[3]), "what": w[4], "program": w[5],
                         "text": " ".join(w[6:])})
        elif w[0] == "level" and len(w) >= 4 and w[1].isdigit():
            levels.append({"id": int(w[1]), "name": w[2], "level": w[3].lower()})
    return {"modes": modes, "learn": learn, "kept": kept, "said": said, "levels": levels}


def syscalls_seen(text):
    """The system calls of the tasks alive, from /proc/helix/tasks (`id name personality kind
    state syscalls`)."""
    total = 0
    for line in text.splitlines():
        w = line.split()
        if len(w) >= 6 and not line.startswith("#") and w[5].isdigit():
            total += int(w[5])
    return total


def state(now_ms=None):
    """/state for the page, on Hélix's own kernel; None elsewhere."""
    if not serve_system.own_kernel():
        return None
    now_ms = int(time.time() * 1000) if now_ms is None else now_ms
    immune = parse_immune(serve_system.read("/proc/helix/immune"))
    uptime_ms = int(float((serve_system.read("/proc/uptime").split() or ["0"])[0]) * 1000)
    # The kernel's times are since boot: as the page's (wall clock), they end now.
    wall = lambda ms: now_ms - max(0, uptime_ms - ms)  # noqa: E731
    audit = []
    for d in immune["said"]:
        item = {"seq": d["seq"], "time_ms": wall(d["ms"]), "text": d["text"], "pid": d["id"],
                "program": d["program"]}
        if d["what"] == "blocked":
            item["kind"] = "policy"
        else:
            item.update(kind="escalation", level=d["what"])
        audit.append(item)
    live = {"connected": True, "run": None, "now_ms": now_ms, "audit": audit, "entries": len(audit),
            "learned": None, "learning": None, "status": None, "kernel": immune["modes"], "kept": immune["kept"]}
    learn = immune["learn"] or {"state": "off", "left": 0}
    if learn["state"] in ("waiting", "counting", "training"):
        # The page counts from started_ms to secs; waiting for a person, it has not started.
        done = learn["state"] == "training"
        left = 0 if done else (LEARN_SECS if learn["state"] == "waiting" else min(LEARN_SECS, learn["left"]))
        live["learning"] = {"secs": LEARN_SECS, "started_ms": now_ms - (LEARN_SECS - left) * 1000,
                            **({"done_ms": now_ms} if done else {})}
        return live
    if "watching" not in immune["modes"].values():
        return live  # connected, but the immune system is off: the page says it is stopped
    law = serve_system.key_values(serve_system.read("/proc/helix/law"))
    counts = {level: 0 for level in LEVELS}
    for t in immune["levels"]:
        if t["level"] in counts:
            counts[t["level"]] += 1
    live["status"] = {
        "time_ms": now_ms,
        "counters": {"syscalls": syscalls_seen(serve_system.read("/proc/helix/tasks")),
                     "policy_blocks": int(law.get("blocks", "0") or 0), "escalations": counts},
        "escalated": [[t["id"], t["name"], t["level"]] for t in immune["levels"] if t["level"] in counts],
    }
    return live
