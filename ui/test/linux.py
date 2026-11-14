"""F1 and T1 (docs/ampliacion.md): ui/serve.py in an Ubuntu 24.04 container, as `ana` (1001, a
person without privileges whose shell is BusyBox's sh, as on Hélix), for the tests that drive it
from this machine (files_test.py --linux, terminal_test.py). serve.py listens on the container's
127.0.0.1:8090, and relay.py takes Docker's published port to it.

    python ui/test/linux.py unit     ui/test/serve_files_test.py in the container, as ana
"""

import json
import os
import secrets
import socket
import subprocess
import sys
import time

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
IMAGE = "helix-ui-linux-test"
HOME = "/home/ana"


def docker(*args, check=True, capture=True, input=None):
    r = subprocess.run(["docker", *args], capture_output=capture, input=input, check=False)
    if check and r.returncode != 0:
        raise RuntimeError(f"docker {' '.join(args[:3])}: {r.stderr.decode('utf-8', 'replace')[-800:]}")
    return r


def image():
    """The test image, built from linux.Dockerfile the first time."""
    if docker("image", "inspect", IMAGE, check=False).returncode != 0:
        docker("build", "-t", IMAGE, "-f", os.path.join(UI, "test", "linux.Dockerfile"), os.path.join(UI, "test"), capture=False)
    return IMAGE


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Container:
    """A container with ui/ (read only) and serve.py running in it as ana."""

    def __init__(self, terminal=True, home=True):
        self.name = "helix-ui-test-" + secrets.token_hex(4)
        self.port = free_port()
        self.terminal, self.home = terminal, home
        self.url = None

    def start(self):
        docker("run", "-d", "--rm", "--name", self.name, "-p", f"127.0.0.1:{self.port}:8091", "-v", f"{UI}:/ui:ro",
               "-e", "TZ=Europe/Madrid", image(), "sleep", "infinity")
        args = ["python3", "-u", "/ui/serve.py", "--state-dir", "/tmp/state", "--port", "8090"]
        args += ["--home", HOME] if self.home else []
        args += ["--terminal"] if self.terminal else []
        args += ["--key-file", "/tmp/state/key.json"]
        self.exec("mkdir", "-p", "/tmp/state")
        self.exec("sh", "-c", 'printf \'{"done": true}\' > /tmp/state/setup.local.json')
        docker("exec", "-d", "-u", "ana", "-w", HOME, "-e", "HOME=" + HOME, "-e", "PATH=/usr/local/bin:/usr/bin:/bin",
               self.name, "sh", "-c", " ".join(args) + " > /tmp/state/serve.log 2>&1")
        docker("exec", "-d", self.name, "python3", "/ui/test/relay.py", "8091", "8090")
        for _ in range(100):
            r = self.exec("cat", "/tmp/state/key.json", check=False)
            if r.returncode == 0 and r.stdout.strip():
                key = json.loads(r.stdout)
                self.key = key["key"]
                self.url = f"http://127.0.0.1:{self.port}/?key={self.key}"
                return self
            time.sleep(0.2)
        raise RuntimeError("serve.py did not start in the container: " + self.exec("cat", "/tmp/state/serve.log", check=False).stdout)

    @property
    def base(self):
        return f"http://127.0.0.1:{self.port}"

    def exec(self, *cmd, user="ana", check=True):
        r = subprocess.run(["docker", "exec", "-u", user, self.name, *cmd], capture_output=True, text=True, encoding="utf-8")
        if check and r.returncode != 0:
            raise RuntimeError(f"{' '.join(cmd)}: {r.stderr[-800:]}")
        return r

    def python(self, code, *args):
        """Runs `code` with the container's Python, as ana; gives what it printed, as JSON."""
        return json.loads(self.exec("python3", "-c", code, *args).stdout)

    def stop(self):
        docker("rm", "-f", self.name, check=False)


def unit():
    """serve_files_test.py in the container, as ana."""
    r = docker("run", "--rm", "-v", f"{UI}:/ui:ro", image(), "runuser", "-u", "ana", "--", "python3",
               "/ui/test/serve_files_test.py", "-v", capture=False, check=False)
    return r.returncode


if __name__ == "__main__":
    if sys.argv[1:] == ["unit"]:
        sys.exit(unit())
    print(__doc__)
