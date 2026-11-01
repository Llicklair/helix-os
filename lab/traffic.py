"""Legitimate traffic for the lab service: reads notes, counts words, uploads.

Usage: python3 traffic.py <seconds> <requests per second> [seed]
"""

import random
import sys
import time
import urllib.parse
import urllib.request

URL = "http://127.0.0.1:8080"
WORDS = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike".split()


def request(rng):
    roll = rng.random()
    if roll < 0.40:
        text = " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, 12)))
        url = f"{URL}/tools/wordcount?" + urllib.parse.urlencode({"text": text})
        return urllib.request.urlopen(url, timeout=10).read()
    if roll < 0.75:
        return urllib.request.urlopen(f"{URL}/notes/note-{rng.randint(1, 20)}.txt", timeout=10).read()
    if roll < 0.90:
        body = " ".join(rng.choice(WORDS) for _ in range(rng.randint(5, 200))).encode()
        return urllib.request.urlopen(urllib.request.Request(f"{URL}/upload", data=body), timeout=10).read()
    return urllib.request.urlopen(f"{URL}/", timeout=10).read()


def main():
    seconds, rate = float(sys.argv[1]), float(sys.argv[2])
    rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else None)
    end = time.time() + seconds
    sent = failed = 0
    while time.time() < end:
        try:
            request(rng)
            sent += 1
        except Exception:
            failed += 1
        time.sleep(rng.expovariate(rate))
    print(f"traffic: {sent} requests, {failed} failed", file=sys.stderr)


if __name__ == "__main__":
    main()
