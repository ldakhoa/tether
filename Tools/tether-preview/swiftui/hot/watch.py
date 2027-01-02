"""Follow one app's source, and serve what Tether Preview needs to keep the running app current."""

from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
import traceback
from urllib.parse import parse_qs, urlsplit

import build
from packages import Packages
from hot.engine import CompileError, Engine

POLL_SECONDS = 0.1
WAIT_SECONDS = 20


class State:
    """What to show now. Readers wait for the version after the one they know."""

    def __init__(self, page):
        self.changed = threading.Condition()
        viewer, notices = page
        self.files = {"/simulator": (viewer, "text/html"), "/licenses.txt": (notices, "text/plain")}
        self.parts = {}
        self.answer = {"version": 0, "build": build.build_id(viewer, notices)}

    def set(self, status, message, engine):
        with self.changed:
            parts = {f"/parts/{part.number}": part for part in engine.parts()}
            self.parts = {path: part.data for path, part in parts.items()}
            self.answer.update(
                version=self.answer["version"] + 1, status=status, message=message, starts=engine.starts,
                parts=[dict(path=path, kind=part.kind, forget=part.forget) for path, part in parts.items()])
            self.changed.notify_all()

    def after(self, version):
        with self.changed:
            self.changed.wait_for(lambda: self.answer["version"] != version, WAIT_SECONDS)
            return json.dumps(self.answer).encode()


class Handler(build.Handler):
    def do_GET(self):
        url, state = urlsplit(self.path), self.server.state
        if url.path == "/changes":
            known = parse_qs(url.query).get("after", ["0"])[0]
            item = state.after(int(known) if known.isdecimal() else 0), "application/json"
        elif url.path in state.parts:
            item = state.parts[url.path], "application/octet-stream"
        else:
            item = state.files.get(url.path)
        self.answer(item)


def stamps(*sources):
    """When each file of the app and its own packages was last written. None while an editor is replacing one."""
    try:
        files = [file for source in sources for file in ([source] if source.is_file() else [
            path for path in source.rglob("*")
            if path.is_file() and not build.SKIPPED.intersection(path.relative_to(source).parts)])]
        return {path: path.stat().st_mtime_ns for path in files} or None
    except OSError:
        return None


def follow(engine, state, seen):
    """Bring the running app up to date after each save. `seen` is from before the app was read."""
    while True:
        time.sleep(POLL_SECONDS)
        now = stamps(engine.source, *engine.folders)
        # A save of several files, or in several steps, counts once it is over.
        if now is None or now == seen:
            continue
        time.sleep(POLL_SECONDS)
        if stamps(engine.source, *engine.folders) != now:
            continue
        seen = now
        update(engine, state)


def update(engine, state):
    started, message = time.monotonic(), ""
    try:
        why = engine.update()
        if why:
            message = f"The app was opened again, because {why}."
        print(f"{message or 'Updated the running app.'} ({time.monotonic() - started:.1f} s)", file=sys.stderr, flush=True)
        state.set("ready", message, engine)
    except subprocess.CalledProcessError as error:
        fail(engine, state, f"{Path(error.cmd[0]).name} failed.\n{(error.stderr or b'').decode(errors='replace')[-2000:]}")
    except (CompileError, OSError, ValueError) as error:
        fail(engine, state, str(error))
    except Exception as error:
        # The next save has to be read even if this one was too much.
        traceback.print_exc()
        fail(engine, state, f"Tether Preview could not load this edit ({type(error).__name__}).")


def fail(engine, state, message):
    print(message, file=sys.stderr, flush=True)
    state.set("failed", message, engine)


def watch(source, name, port, tether, options):
    """Compile the app, open it in Tether Preview and keep it current until either is stopped."""
    if tether and not tether.is_file():
        raise ValueError(f"{tether} is missing. Run make web-preview at the root of the checkout.")
    engine = Engine(source, name)
    files = build.swift_sources(engine.source)
    build.check_tools()
    seen = stamps(engine.source, *Packages(engine.source, files).folders())
    try:
        state = State(engine.start())
    except CompileError as error:
        raise ValueError(str(error)) from None
    state.set("ready", "", engine)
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
