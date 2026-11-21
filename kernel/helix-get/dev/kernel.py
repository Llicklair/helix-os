#!/usr/bin/env python3
"""A stand-in of Hélix's kernel for helix-get's `package` and `forget` proposals, only to try
helix-get on Linux (built with its `dev` feature; never on the sealed disk). It does what
person.rs and approvals.rs do with them (ampliacion.md, A3): it reads every `file` itself and
writes its size and SHA-256, keeps a listing as /dev/helix/proposals says it, and plays a person
who decides as it is told, one decision a proposal, in order.

  kernel.py <folder> <decisions: a|r, one each package proposal, e.g. "r,a">
"""
import hashlib
import os
import sys
import time

folder, decisions = sys.argv[1], sys.argv[2].split(",")
listing = []  # blocks: [id, title, state, lines]
approved = set()  # (sha256, uid, package)


def write_listing():
    out = ""
    for id_, title, state, lines in listing:
        out += f"proposal {id_} {title} {state}\n" + "".join(f"{l}\n" for l in lines) + "end\n"
    with open(os.path.join(folder, "listing.tmp"), "w") as f:
        f.write(out)
    os.replace(os.path.join(folder, "listing.tmp"), os.path.join(folder, "listing"))


def block(i):
    id_, title, state, lines = listing[i]
    return f"proposal {id_} {title} {state}\n" + "".join(f"{l}\n" for l in lines) + "end\n"


def take(pid, text):
    head, why, *rest = text.split("\n")
    words = head.split()
    if words[0] == "forget":
        gone = {a for a in approved if a[2] == words[1]}
        approved.difference_update(gone)
        listing.append([len(listing) + 1, f"forget {words[1]}", "approved",
                        [f"by helix-get {pid}", f"why {why}", f"text forgot {len(gone)} approval(s)",
                         "decided 0 by the kernel: taking away needs no person"]])
        return block(len(listing) - 1)
    if words[0] != "package" or len(words) != 3:
        raise ValueError("EINVAL")
    lines = [f"by helix-get {pid}", f"why {why}"]
    for line in rest:
        if not line:
            continue
        if line.startswith("file "):
            _, pkg, path = line.split(" ", 2)
            data = open(path, "rb").read()
            lines.append(f"text file {pkg} {len(data)} {hashlib.sha256(data).hexdigest()} {path}")
        elif line.startswith(("from ", "with ")):
            lines.append(f"text {line}")
        else:
            raise ValueError("EINVAL")
    listing.append([len(listing) + 1, f"package {words[1]} {words[2]}", "pending", lines])
    return block(len(listing) - 1)


write_listing()
print("kernel.py: listening", flush=True)
while True:
    for name in sorted(os.listdir(folder)):
        if not name.startswith("in-") or name.endswith(".tmp"):
            continue
        pid = name[3:]
        text = open(os.path.join(folder, name)).read()
        os.remove(os.path.join(folder, name))
        try:
            answer = take(pid, text)
        except (ValueError, OSError) as e:
            answer = f"error {e}"
        with open(os.path.join(folder, f"out-{pid}"), "w") as f:
            f.write(answer)
        write_listing()
        print(f"kernel.py: {answer.splitlines()[0]}", flush=True)
    for entry in listing:
        if entry[2] == "pending" and decisions:
            time.sleep(1)
            d = decisions.pop(0)
            entry[2] = "approved" if d == "a" else "rejected"
            entry[3].append("decided 0 by the person at the console")
            if d == "a":
                for l in entry[3]:
                    if l.startswith("text file "):
                        _, _, pkg, _, sha, _ = l.split(" ", 5)
                        approved.add((sha, 0, pkg))
            write_listing()
            print(f"kernel.py: proposal {entry[0]} {entry[2]}", flush=True)
    time.sleep(0.2)
