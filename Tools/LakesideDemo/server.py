#!/usr/bin/env python3
"""The booking server Lakeside talks to when it is launched with -LakesideServer <url>.

It listens on this Mac only, keeps nothing on disk, and answers with made-up data:

    POST /bookings   201 with a confirmation, or 422 when the booking is rejected
    GET  /bookings   the bookings this run accepted or rejected, newest last
    POST /reset      forgets them
    GET  /health     {"ok": true}

A booking is rejected when the app's scenario is "reject" (the X-Lakeside-Scenario header) or
when --reject names the platform that sent it (X-Lakeside-Platform). "slow" waits three seconds.

    python3 Tools/LakesideDemo/server.py
    python3 Tools/LakesideDemo/server.py --reject android
    python3 Tools/LakesideDemo/server.py --port 8788 --delay-ms 500
"""

import argparse
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CONFIRMATION = "LK-2048"
REQUIRED = ("listingId", "checkIn", "checkOut", "guests", "total")


class Bookings:
    def __init__(self):
        self.lock = threading.Lock()
        self.entries = []

    def add(self, entry):
        with self.lock:
            self.entries.append(entry)

    def list(self):
        with self.lock:
            return list(self.entries)

    def clear(self):
        with self.lock:
            self.entries.clear()


def make_handler(options, bookings):
    class Handler(BaseHTTPRequestHandler):
        server_version = "LakesideFixture/1.0"

        def do_GET(self):
            if self.path == "/health":
                self.reply(200, {"ok": True})
            elif self.path == "/bookings":
                self.reply(200, {"bookings": bookings.list()})
            else:
                self.reply(404, {"error": "not_found"})

        def do_POST(self):
            if self.path == "/reset":
                bookings.clear()
                self.reply(200, {"ok": True})
                return
            if self.path != "/bookings":
                self.reply(404, {"error": "not_found"})
                return
            length = int(self.headers.get("Content-Length") or 0)
            try:
                body = json.loads(self.rfile.read(length) or b"{}")
            except json.JSONDecodeError:
                self.reply(400, {"error": "invalid_json"})
                return
            missing = [key for key in REQUIRED if key not in body] if isinstance(body, dict) else list(REQUIRED)
            if missing:
                self.reply(400, {"error": "missing_fields", "fields": missing})
                return
            platform = (self.headers.get("X-Lakeside-Platform") or body.get("platform") or "unknown").lower()
            scenario = (self.headers.get("X-Lakeside-Scenario") or "success").lower()
            attempt = self.headers.get("X-Lakeside-Attempt") or str(body.get("attempt", 1))
            if options.delay_ms:
                time.sleep(options.delay_ms / 1000)
            if scenario == "slow":
                time.sleep(3)
            rejected = scenario == "reject" or options.reject in ("all", platform)
            entry = {
                "platform": platform,
                "scenario": scenario,
                "attempt": attempt,
                "listingId": body["listingId"],
                "checkIn": body["checkIn"],
                "checkOut": body["checkOut"],
                "guests": body["guests"],
                "total": body["total"],
            }
            if rejected:
                entry["status"] = 422
                bookings.add(entry)
                self.reply(422, {
                    "error": "dates_unavailable",
                    "message": "Jun 12 – 15 is no longer available.",
                })
            else:
                entry["status"] = 201
                entry["id"] = CONFIRMATION
                bookings.add(entry)
                self.reply(201, {
                    "id": CONFIRMATION,
                    "status": "confirmed",
                    "listingId": body["listingId"],
                    "checkIn": body["checkIn"],
                    "checkOut": body["checkOut"],
                    "guests": body["guests"],
                    "total": body["total"],
                    "currency": body.get("currency", "USD"),
                })

        def reply(self, status, payload):
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, format, *args):
            platform = self.headers.get("X-Lakeside-Platform", "-") if self.headers else "-"
            scenario = self.headers.get("X-Lakeside-Scenario", "-") if self.headers else "-"
            sys.stdout.write(f"{self.log_date_time_string()}  {platform:8} {scenario:8} {format % args}\n")
            sys.stdout.flush()

    return Handler


def main():
    parser = argparse.ArgumentParser(description="Lakeside's made-up booking server.")
    parser.add_argument("--host", default="127.0.0.1", help="address to listen on (default 127.0.0.1)")
    parser.add_argument("--port", type=int, default=8787, help="port to listen on (default 8787)")
    parser.add_argument(
        "--reject", choices=("none", "all", "ios", "android"), default="none",
        help="reject every booking from this platform with 422 (default none)")
    parser.add_argument("--delay-ms", type=int, default=0, help="wait this long before every booking answer")
    options = parser.parse_args()

    server = ThreadingHTTPServer((options.host, options.port), make_handler(options, Bookings()))
    print(f"Lakeside booking server on http://{options.host}:{options.port} (reject: {options.reject})", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
