"""Keep the app on the screen current while its source is edited.

The runner (`swiftui/build.py watch`) serves a page without an app, and beside it the parts that make
the app: its assets, its code and the latest edit. This reads them from its loopback port and hands
them to whatever shows the app. Its page never changes.
"""

import base64
import http.client
import json
import re
import secrets
import sys
import threading
import time

RETRY_SECONDS = 2
# Well within what a proxy in between allows a request.
WAIT_SECONDS = 15
STATES = ("ready", "failed")
KINDS = ("assets", "library", "app", "edit", "lines")


class Follower:
    def __init__(self, read, screens):
        """`read(path, type)` gets an answer of the runner. `screens` are the apps that run here, or
        None if they run in the visitors' browsers, which ask for `edits` instead."""
        self.read, self.screens = read, screens
        self.changed = threading.Condition()
        # Versions and addresses start over with each server, and a tab may outlive one.
        self.id = secrets.token_hex(8)
        self.version, self.news = 0, dict(version=0, status="ready", message="")
        self.seen, self.starts, self.parts = 0, None, {}

    def start(self):
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            try:
                self.step()
            except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException) as error:
                # The runner may have ended.
                print(f"Could not read the edited app ({type(error).__name__}).", file=sys.stderr, flush=True)
                time.sleep(RETRY_SECONDS)

    def step(self):
        answer = json.loads(self.read(f"/changes?after={self.seen}", "application/json"))
        version, starts, status, message = (answer[key] for key in ("version", "starts", "status", "message"))
        if (type(version) is not int or type(starts) is not int or status not in STATES
                or not isinstance(message, str)):
            raise ValueError("Unexpected answer.")
        if version == self.seen:
            return
        # A part never changes under its address.
        parts = {item["path"]: self.parts.get(item["path"]) or self.part(item) for item in answer["parts"]}
        new = [part for path, part in parts.items() if path not in self.parts]
        if self.screens and starts != self.starts:
            self.screens.restart(list(parts.values()))
        elif self.screens and new:
            self.screens.change(list(parts.values()), new)
        with self.changed:
            self.starts, self.parts, self.seen = starts, parts, version
            self.version += 1
            self.news = dict(version=self.version, status=status, message=message[:4000])
            self.changed.notify_all()

    def part(self, item):
        path, kind, forget = item["path"], item["kind"], item["forget"]
        if (not re.fullmatch(r"/parts/[0-9]{1,9}", path) or kind not in KINDS
                or not all(isinstance(name, str) for name in forget)):
            raise ValueError("Unexpected part.")
        code = base64.b64encode(self.read(path, "application/octet-stream")).decode()
        return dict(kind=kind, code=code, forget=forget)

    def after(self, version):
        """The news a page that knows `version` has not seen, or None."""
        with self.changed:
            return None if self.version == version else self.news

    def edits(self, version, server=None):
        """The news and what the app is made of. Waits a moment for more than `version`, unless that is
        what another `server` said."""
        with self.changed:
            self.changed.wait_for(lambda: self.version != version or server not in (None, self.id), WAIT_SECONDS)
            parts = [dict(path=path, kind=part["kind"], forget=part["forget"]) for path, part in self.parts.items()]
            return dict(self.news, server=self.id, starts=self.starts or 0, parts=parts)
