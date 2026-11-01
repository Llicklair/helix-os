#!/usr/bin/env python3
"""helix-powercheck.service (test image, only with the helix.powertest credential): asks
the shell server to power the machine off, as the desktop's power menu does
(docs/sistema.md, hito G1). helix-power.service does the rest; boot-test.sh checks that
the machine went down by itself."""

import json
import time
import urllib.request

SHELL = "http://127.0.0.1:8090"

for _ in range(300):
    try:
        urllib.request.urlopen(SHELL + "/system", timeout=5)
        break
    except Exception:
        time.sleep(1)
time.sleep(5)  # let the desktop come up first: it is part of what is being shut down
request = urllib.request.Request(SHELL + "/power", data=json.dumps({"action": "poweroff"}).encode(), method="POST",
                                 headers={"Content-Type": "application/json"})
answer = urllib.request.urlopen(request, timeout=10).read().decode()
with open("/dev/console", "w") as console:
    console.write(f"HELIX-POWER: asked the shell to power off: {answer}\n")
