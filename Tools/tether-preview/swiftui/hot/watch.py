"""Follow one app's source, and serve what Tether Preview needs to keep the running app current."""

from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
from urllib.parse import parse_qs, urlsplit

import build
from hot.engine import CompileError, Engine, Restart

POLL_SECONDS = 0.1
WAIT_SECONDS = 20


class State:
    """What to show now. Readers wait for the version after the one they know."""

    def __init__(self):
        self.changed = threading.Condition()
        self.version = 0
        self.files, self.modules = {}, {}
        self.answer = {}
        self.stopped = None

    def set(self, status, message="", page=None, modules=None):
        with self.changed:
            if page:
                viewer, notices = page
                self.files = {"/simulator": (viewer, "text/html"), "/licenses.txt": (notices, "text/plain")}
                self.answer["build"] = build.build_id(viewer, notices)
                modules = []
            if modules is not None:
                self.modules = {f"/modules/{module.number}": module.data for module in modules}
                self.answer["modules"] = [
                    dict(path=f"/modules/{module.number}", isWhole=module.whole, forget=module.forget) for module in modules]
            self.version += 1
            self.answer.update(version=self.version, status=status, message=message)
            self.changed.notify_all()

    def take_stopped(self):
        """Whether an app that opened the current build stopped before it could show anything."""
        with self.changed:
            build, self.stopped = self.stopped, None
            return build is not None and build == self.answer["build"]

    def after(self, version):
        with self.changed:
            self.changed.wait_for(lambda: self.version != version, WAIT_SECONDS)
            return json.dumps(self.answer).encode()


class Handler(build.Handler):
    def do_GET(self):
        url, state = urlsplit(self.path), self.server.state
        if url.path == "/changes":
            known = parse_qs(url.query).get("after", ["0"])[0]
            item = state.after(int(known) if known.isdecimal() else 0), "application/json"
        elif url.path == "/stopped":
            state.stopped = parse_qs(url.query).get("build", [None])[0]
            item = b"{}", "application/json"
        elif url.path in state.modules:
            item = state.modules[url.path], "application/wasm"
        else:
            item = state.files.get(url.path)
        self.answer(item)


def stamps(source):
    """When each file of the app was last written. None while an editor is replacing one."""
    try:
        files = [source] if source.is_file() else [
            path for path in source.rglob("*")
            if path.is_file() and not build.SKIPPED.intersection(path.relative_to(source).parts)]
        return {path: path.stat().st_mtime_ns for path in files} or None
    except OSError:
        return None


def follow(engine, state, seen):
    """Bring the running app up to date after each save. `seen` is from before the first build."""
    while True:
        time.sleep(POLL_SECONDS)
        if state.take_stopped() and engine.running is not None:
            engine.reset("the app stopped as it opened")
            update(engine, state)
            continue
        now = stamps(engine.source)
        # A save of several files, or in several steps, counts once it is over.
        if now is None or now == seen:
            continue
        time.sleep(POLL_SECONDS)
        if stamps(engine.source) != now:
            continue
        seen = now
        update(engine, state)


def update(engine, state):
    started = time.monotonic()

    def say(text):
        print(f"{text} ({time.monotonic() - started:.1f} s)", file=sys.stderr, flush=True)

    try:
        try:
            engine.update()
            state.set("ready", modules=engine.modules())
            say("Updated the running app")
        except Restart as reason:
            print(f"Building again, because {reason}.", file=sys.stderr, flush=True)
            state.set("building", f"Building again, because {reason}.")
            state.set("ready", page=engine.start())
            say("Restarted the app")
    except CompileError as error:
        state.set("failed", str(error))
        print(error, file=sys.stderr, flush=True)
    except subprocess.CalledProcessError as error:
        why = engine.explain() or f"{Path(error.cmd[0]).name} failed. The output of the watch command says why."
        engine.reset()
        state.set("failed", why)
    except (OSError, ValueError) as error:
        state.set("failed", str(error))
        print(error, file=sys.stderr, flush=True)


def watch(source, name, port, tether, options):
    """Build the app, open it in Tether Preview and keep it current until either is stopped."""
    if tether and not tether.is_file():
        raise ValueError(f"{tether} is missing. Run make web-preview at the root of the checkout.")
    engine, state = Engine(source, name), State()
    seen = stamps(engine.source)
    try:
        state.set("ready", page=engine.start())
    except CompileError as error:
        raise ValueError(str(error)) from None
    with ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        server.daemon_threads = True
        server.state = state
        threading.Thread(target=server.serve_forever, daemon=True).start()
        threading.Thread(target=follow, args=(engine, state, seen), daemon=True).start()
        print(f"Watching {source}. Save a file to change the running app.", file=sys.stderr, flush=True)
        command = [sys.executable, str(tether), "--swift-port", str(server.server_port), "--build-id",
                   state.answer["build"], "--follow", "--name", engine.name, *options]
        app = subprocess.Popen(command)
        try:
            return app.wait()
        finally:
            app.terminate()
            app.wait()
