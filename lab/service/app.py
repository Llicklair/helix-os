"""Lab service: a small notes-and-tools web app with two deliberate flaws.

  GET  /notes/<name>          path traversal: the name is joined without checks
  GET  /tools/wordcount?text  command injection: the text goes through a shell
  POST /upload                stores the body under /srv/uploads
"""

import http.server
import os
import subprocess
import threading
import time
import urllib.parse

NOTES = "/srv/notes"
UPLOADS = "/srv/uploads"


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, code, body):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        if url.path == "/":
            return self.reply(200, "notes service\n")
        if url.path.startswith("/notes/"):
            name = urllib.parse.unquote(url.path[len("/notes/"):])
            try:
                with open(os.path.join(NOTES, name), "rb") as f:  # FLAW: no path check
                    return self.reply(200, f.read())
            except OSError:
                return self.reply(404, "no such note\n")
        if url.path == "/tools/wordcount":
            text = urllib.parse.parse_qs(url.query).get("text", [""])[0]
            out = subprocess.run(  # FLAW: user text inside a shell command
                f"echo '{text}' | wc -w", shell=True, capture_output=True, text=True, timeout=60
            )
            return self.reply(200, out.stdout)
        return self.reply(404, "not found\n")

    def do_POST(self):
        if self.path != "/upload":
            return self.reply(404, "not found\n")
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        name = f"{threading.get_ident()}-{time.time_ns()}.txt"
        with open(os.path.join(UPLOADS, name), "wb") as f:
            f.write(body)
        return self.reply(201, "stored\n")


if __name__ == "__main__":
    os.makedirs(UPLOADS, exist_ok=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", 8080), Handler).serve_forever()
