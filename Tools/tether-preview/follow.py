"""Keep the app on the screen current while its source is edited.

The runner (`swiftui/build.py watch`) compiles each saved edit into a WebAssembly module. This reads
them from its loopback port and hands them to the screens. An edit that a running app cannot take in
arrives as a new build instead, under the address of the first one.
"""

import base64
import http.client
import json
import re
import sys
import threading
import time

RETRY_SECONDS = 2
STATES = ("ready", "building", "failed")


class Follower:
    def __init__(self, read, load, screens, install):
        """`read(path, type)` gets an answer of the runner, `load(build)` a page and its notices, and
        `install(page, notices)` puts them in place of the ones that new screens open."""
        self.read, self.load, self.screens, self.install = read, load, screens, install
        self.changed = threading.Condition()
        self.version, self.news = 0, dict(version=0, status="ready", message="")
        self.seen, self.build, self.paths = 0, None, []

    def start(self, build):
        self.build = build
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            try:
                self.step()
            except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException) as error:
                # The runner may be between two builds, or have ended.
                print(f"Could not read the edited app ({type(error).__name__}).", file=sys.stderr, flush=True)
                time.sleep(RETRY_SECONDS)

    def step(self):
        answer = json.loads(self.read(f"/changes?after={self.seen}", "application/json"))
        version, build, status, message = (answer[key] for key in ("version", "build", "status", "message"))
        if type(version) is not int or status not in STATES or not isinstance(message, str):
            raise ValueError("Unexpected answer.")
        if version == self.seen:
            return
        if build != self.build:
            page, notices = self.load(build)
            self.install(page, notices)
            self.screens.restart()
            self.build, self.paths = build, []
        modules = [self.module(item) for item in answer["modules"]]
        paths = [item["path"] for item in answer["modules"]]
        if paths != self.paths:
            self.screens.change(modules, [m for m, path in zip(modules, paths) if path not in self.paths])
            self.paths = paths
        self.seen = version
        self.tell(status, message)

    def module(self, item):
        path, forget = item["path"], item["forget"]
        if not re.fullmatch(r"/modules/[0-9]{1,9}", path) or not all(isinstance(name, str) for name in forget):
            raise ValueError("Unexpected module.")
        code = base64.b64encode(self.read(path, "application/wasm")).decode()
        return dict(code=code, isWhole=item["isWhole"] is True, forget=forget)

    def stopped(self):
        """Ask for a new build, because the code there is stops as it starts. Does not wait."""
        def ask(build):
            try:
                self.read(f"/stopped?build={build}", "application/json")
            except (OSError, ValueError, http.client.HTTPException) as error:
                print(f"Could not ask for a new build ({type(error).__name__}).", file=sys.stderr, flush=True)
        threading.Thread(target=ask, args=(self.build,), daemon=True).start()

    def tell(self, status, message):
        with self.changed:
            self.version += 1
            self.news = dict(version=self.version, status=status, message=message[:4000])
            self.changed.notify_all()

    def after(self, version):
        """The news a page that knows `version` has not seen, or None."""
        with self.changed:
            return None if self.version == version else self.news
