"""A local page for the Safari workload. Its request log is the ground truth for what Safari did.

`GET /page.html` shows a "Send hit" button and the number of hits so far; pressing it requests
`POST /hit`, which the server logs as a `tap` of the control `hit` and a `state` event.
"""

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PAGE = """<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
<style>body{{font:22px -apple-system;margin:24px}}button{{font-size:24px;padding:10px 18px}}</style>
<h1>Bench page</h1><p id="hits">Hits: {count}</p>
<button id="hit" onclick="fetch('/hit',{{method:'POST'}}).then(r=>r.text()).then(t=>document.getElementById('hits').innerText='Hits: '+t)">Send hit</button>
"""


class PageServer:
    def __init__(self):
        self.events = []
        self.hits = 0
        self.lock = threading.Lock()
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                with outer.lock:
                    body = PAGE.format(count=outer.hits).encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                with outer.lock:
                    outer.hits += 1
                    n = outer.hits
                    now = time.monotonic_ns()
                    outer.events.append({"event": "tap", "control": "hit", "n": n, "t": now})
                    outer.events.append({"event": "state", "control": "hit", "status": f"Hits: {n}", "t": now})
                body = str(n).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    @property
    def url(self):
        return f"http://127.0.0.1:{self.port}/page.html"

    def log_text(self):
        with self.lock:
            return "\n".join(json.dumps(e) for e in self.events)

    def stop(self):
        self.httpd.shutdown()


class LogServer:
    """Collects the event log of fixtures that cannot write a file (React Native, Flutter).

    The app POSTs each event as one JSON object to `/log`. The server numbers it and keeps it in
    order; `log_text()` returns the lines the way a fixture's own file would hold them. The app reaches
    the Mac at `127.0.0.1` from a simulator and at `10.0.2.2` from an Android emulator.
    """

    DEFAULT_PORT = 47615

    def __init__(self, port=DEFAULT_PORT):
        self.events = []
        self.lock = threading.Lock()
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                try:
                    event = json.loads(self.rfile.read(length) or b"{}")
                except ValueError:
                    event = None
                if isinstance(event, dict) and event.get("event"):
                    with outer.lock:
                        event["seq"] = len(outer.events) + 1
                        event["t"] = time.monotonic_ns()
                        outer.events.append(event)
                self.send_response(204)
                self.send_header("Access-Control-Allow-Origin", "*")
                self.end_headers()

        self.httpd = ThreadingHTTPServer(("127.0.0.1", port), Handler)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def log_text(self):
        with self.lock:
            return "\n".join(json.dumps(e, sort_keys=True) for e in self.events)

    def stop(self):
        self.httpd.shutdown()
