"""Legitimate traffic for the lab service: reads notes, counts words, uploads.

Usage: python3 traffic.py <seconds> <requests per second> [seed] [wide]

With `wide` (gate 1b', docs/fase1.md) half the requests go through nginx instead (static
pages, the worker's stats, and the service behind the proxy), and every two minutes
there is a 20-second burst at three times the rate.
"""

import random
import sys
import time
import urllib.parse
import urllib.request

URL = "http://127.0.0.1:8080"
NGINX = "http://127.0.0.1:8081"
WORDS = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike".split()
PAGES = ["/", "/about.html", "/docs/guide.html", "/docs/faq.html", "/style.css", "/stats.txt"]
BURST_EVERY, BURST_SECS, BURST_RATE = 120, 20, 3


def get(url):
    return urllib.request.urlopen(url, timeout=10).read()


def service(rng, base):
    roll = rng.random()
    if roll < 0.40:
        text = " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, 12)))
        return get(f"{base}/tools/wordcount?" + urllib.parse.urlencode({"text": text}))
    if roll < 0.75:
        return get(f"{base}/notes/note-{rng.randint(1, 20)}.txt")
    if roll < 0.90:
        body = " ".join(rng.choice(WORDS) for _ in range(rng.randint(5, 200))).encode()
        return urllib.request.urlopen(urllib.request.Request(f"{base}/upload", data=body), timeout=10).read()
    return get(f"{base}/")


def request(rng, wide):
    if not wide:
        return service(rng, URL)
    roll = rng.random()
    if roll < 0.5:
        return service(rng, URL)
    if roll < 0.8:
        return get(NGINX + rng.choice(PAGES))
    return service(rng, f"{NGINX}/app")


def main():
    seconds, rate = float(sys.argv[1]), float(sys.argv[2])
    rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else None)
    wide = len(sys.argv) > 4 and sys.argv[4] == "wide"
    start = time.time()
    end = start + seconds
    sent = failed = 0
    while time.time() < end:
        try:
            request(rng, wide)
            sent += 1
        except Exception:
            failed += 1
        burst = wide and (time.time() - start) % BURST_EVERY < BURST_SECS
        time.sleep(rng.expovariate(rate * (BURST_RATE if burst else 1)))
    print(f"traffic: {sent} requests, {failed} failed", file=sys.stderr)


if __name__ == "__main__":
    main()
