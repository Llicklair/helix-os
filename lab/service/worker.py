"""Wide lab worker (docs/fase1.md, gate 1b'): processes the notes service's uploads.

Every couple of seconds it takes the uploads that are complete, counts their words and
their most common word into SQLite, and moves them to /srv/processed. Once a minute it
writes a summary that nginx serves as /stats.txt.
"""

import collections
import os
import sqlite3
import time

UPLOADS = "/srv/uploads"
PROCESSED = "/srv/processed"
DB = "/srv/stats.db"
SUMMARY = "/srv/static/stats.txt"


def process(db, name):
    path = os.path.join(UPLOADS, name)
    with open(path, encoding="utf-8", errors="replace") as f:
        words = f.read().split()
    top = collections.Counter(words).most_common(1)
    db.execute("INSERT INTO uploads VALUES (?, ?, ?)", (name, len(words), top[0][0] if top else ""))
    db.commit()
    os.replace(path, os.path.join(PROCESSED, name))


def summarize(db):
    count, words = db.execute("SELECT COUNT(*), COALESCE(SUM(words), 0) FROM uploads").fetchone()
    tops = db.execute("SELECT top, COUNT(*) FROM uploads GROUP BY top ORDER BY 2 DESC LIMIT 3").fetchall()
    tmp = SUMMARY + ".tmp"
    with open(tmp, "w") as f:
        f.write(f"uploads {count}\nwords {words}\n")
        f.writelines(f"top {w} {n}\n" for w, n in tops)
    os.replace(tmp, SUMMARY)


def main():
    os.makedirs(PROCESSED, exist_ok=True)
    db = sqlite3.connect(DB)
    db.execute("CREATE TABLE IF NOT EXISTS uploads (name TEXT, words INTEGER, top TEXT)")
    last_summary = 0.0
    while True:
        now = time.time()
        for name in sorted(os.listdir(UPLOADS)):
            # Only uploads that are a second old: the service may still be writing newer ones.
            if now - os.path.getmtime(os.path.join(UPLOADS, name)) >= 1:
                process(db, name)
        if now - last_summary >= 60:
            summarize(db)
            last_summary = now
        time.sleep(2)


if __name__ == "__main__":
    main()
