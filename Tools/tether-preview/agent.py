"""Optional MCP peer for a single Live preview, over a new owner-only Unix socket.

The Tether CLI and the stdio helper speak the same line-delimited JSON-RPC here.
A call has to reach the visible simulator tab. There is no native device fallback.
"""

import argparse
import json
import math
import os
from pathlib import Path
import re
import secrets
import shlex
import socket
import socketserver
import stat
import sys
import tempfile
import threading
import time

VERSION = "2025-06-18"
LINE_LIMIT = 65536
SOCKET_NAME = "preview.sock"
DIRECTORY_PREFIX = "tether-preview-"
STRING = {"type": "string"}
BOOL = {"type": "boolean"}
NUMBER = {"type": "number"}
FORMAT = {"type": "string", "enum": ["text", "json"]}


def tool(name, description, fields, required=()):
    properties = {} if name == "list_devices" else {
        "device": {"type": "string", "description": "The selected browser simulator's exact ID or name."}
    }
    properties.update(fields)
    return {
        "name": name, "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": list(required),
                        "additionalProperties": False},
    }


TOOLS = [
    tool("list_devices", "List browser simulators in the active Tether Preview tab.",
         {"state": {"type": "string", "enum": ["all", "booted"]}, "format": FORMAT}),
    tool("describe_ui", "Read the app's visible labels and upright frames in points, and the line of the source that each comes from.",
         {"refs": BOOL, "format": FORMAT, "interactive_only": BOOL, "reading_order": BOOL}),
    tool("screenshot", "Capture the app display only, in points.",
         {"format": {"type": "string", "enum": ["png"]}, "resolution": {"type": "string", "enum": ["points"]}}),
    tool("tap", "Tap one unique visible label or an upright point in the selected app.",
         {"label": STRING, "role": STRING, "x": NUMBER, "y": NUMBER, "ref": STRING}),
    tool("get_device_settings", "Read the browser display, appearance and posture.", {"format": FORMAT}),
    tool("set_device_setting", "Fold iPhone Duo or change the selected app's display preference.",
         {"setting": {"type": "string", "enum": ["posture", "hinge_angle", "appearance",
                                                 "reduce_motion", "increase_contrast", "text_size"]},
          "value": {"type": ["string", "number", "boolean"]}}, ("setting", "value")),
    tool("set_device_language", "Change the language of the app, such as de or ar, and the region, such as DE.",
         {"language": STRING, "region": STRING}, ("language",)),
    tool("list_apps", "Read the installed build.", {"format": FORMAT, "running_only": BOOL, "include_system": BOOL}),
    tool("view_code", "Find the code of the view at an upright point: the file and line of it and of each view around it, from "
         "the innermost to the outermost. Without a point it is the view that the person selected last, which is what they mean "
         "by this view.", {"x": NUMBER, "y": NUMBER}),
    tool("list_previews", "List the #Previews in the app's source, with their files and lines, and which one is shown.", {}),
    tool("open_preview", "Show one of the app's #Previews on the selected simulator, without going through the app. "
         "Without an id, show the app again.", {"id": STRING}),
    tool("capture_preview", "Take a picture of a #Preview, or of the app as it opens without an id. The simulator keeps what "
         "it shows. Check a screen on each display, in dark, with large text and in the app's other languages this way.",
         {"id": STRING, "display": {"type": "string", "enum": ["iphone", "ipad", "duo_cover", "duo_inner"]},
          "appearance": {"type": "string", "enum": ["light", "dark"]},
          "text_size": STRING, "language": STRING}),
    tool("list_reviews", "List saved reviews for this simulator.",
         {"format": FORMAT, "open_only": BOOL, "limit": {"type": "integer"}}),
    tool("get_review", "Read a saved review. Request pictures only when needed.",
         {"id": STRING, "format": FORMAT, "include_images": BOOL, "raw_screens": BOOL, "screens_only": BOOL}, ("id",)),
]
SCHEMAS = {entry["name"]: entry["inputSchema"] for entry in TOOLS}


def failure(message):
    return {"content": [{"type": "text", "text": message}], "isError": True}


def valid_arguments(name, args):
    schema = SCHEMAS.get(name)
    if not schema or not isinstance(args, dict) or not all(key in args for key in schema["required"]):
        return False
    for key, value in args.items():
        rule = schema["properties"].get(key)
        if rule is None:
            return False
        kind = {str: "string", bool: "boolean", float: "number", int: "integer"}.get(type(value))
        allowed = rule["type"] if isinstance(rule["type"], list) else [rule["type"]]
        if not (kind in allowed or (kind == "integer" and "number" in allowed)):
            return False
        if kind == "number" and not math.isfinite(value):
            return False
        if "enum" in rule and value not in rule["enum"]:
            return False
    return True


class Agent:
    def __init__(self):
        self.directory = tempfile.TemporaryDirectory(prefix=DIRECTORY_PREFIX)
        self.path = str(Path(self.directory.name) / SOCKET_NAME)
        self.server = socketserver.ThreadingUnixStreamServer(self.path, Handler)
        self.server.daemon_threads = True
        os.chmod(self.path, 0o600)
        self.server.agent = self
        self.condition = threading.Condition()
        self.client = None
        self.last_poll = 0
        self.pending = None
        self.connected = 0
        self.worker = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.worker.start()

    def setup(self):
        command = [sys.executable, str(Path(sys.argv[0]).absolute()), "mcp", "--socket", self.path]
        return {"address": self.path, "command": " ".join(shlex.quote(value) for value in command)}

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join()
        self.directory.cleanup()

    def exchange(self, request):
        """One tab owns the channel. Never replay a delivered action on timeout."""
        client = request.get("client")
        if not isinstance(client, str) or not re.fullmatch("[0-9a-f]{32}", client):
            raise ValueError("Invalid tab.")
        with self.condition:
            now = time.monotonic()
            if request.get("action") == "leave":
                # A reload can release an idle channel immediately. A pending
                # call must finish or expire against its original tab.
                if self.client == client and not self.pending:
                    self.client = None
                    self.condition.notify_all()
                return {}
            if request.get("action") == "answer":
                job = self.pending
                if (not job or not job.get("sent") or "response" in job or job["client"] != client
                        or job["id"] != request.get("id") or not isinstance(request.get("result"), dict)):
                    raise ValueError("Expired request.")
                job["response"] = request["result"]
                self.condition.notify_all()
                return {}
            if request.get("action") != "poll":
                raise ValueError("Unknown request.")
            if self.client and client != self.client and (now - self.last_poll < 4 or self.pending):
                return {"available": False}
            # Report ownership on the first poll so the toolbar can settle immediately.
            first = self.client != client
            self.client = client
            self.last_poll = now
            ready = lambda: self.pending is not None and not self.pending.get("sent")
            if not first and not ready():
                self.condition.wait(timeout=1)
            if self.client != client:
                return {"available": False}
            response = {"available": True, "agents": self.connected}
            if ready() and self.pending["client"] == client:
                self.pending["sent"] = True
                response["call"] = {k: self.pending[k] for k in ("id", "tool", "args")}
            return response

    def call(self, params):
        name, args = params.get("name"), params.get("arguments", {})
        if not isinstance(name, str) or not valid_arguments(name, args):
            return failure("Unsupported tool or arguments. Read this preview's tools/list.")
        with self.condition:
            if not self.client or time.monotonic() - self.last_poll > 4:
                return failure("Open Tether Live in one visible tab and select the simulator.")
            if self.pending:
                return failure("Another agent request is in progress.")
            task = {"id": secrets.token_hex(16), "tool": name, "args": args, "client": self.client}
            self.pending = task
            self.condition.notify_all()
            self.condition.wait_for(lambda: "response" in task, timeout=15)
            self.pending = None
            return task.get("response", failure("Tether did not confirm the action. Check the screen before retrying."))


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        agent = self.server.agent
        initialized = False
        try:
            while line := self.rfile.readline(LINE_LIMIT + 1):
                if len(line) > LINE_LIMIT:
                    break
                request = json.loads(line)
                if not isinstance(request, dict) or request.get("jsonrpc") != "2.0":
                    break
                if "id" not in request:
                    continue
                reply = {"jsonrpc": "2.0", "id": request["id"]}
                method = request.get("method")
                params = request.get("params") or {}
                if not isinstance(params, dict):
                    break
                if method == "initialize" and not initialized:
                    initialized = True
                    with agent.condition:
                        agent.connected += 1
                        agent.condition.notify_all()
                    reply["result"] = {
                        "protocolVersion": VERSION, "capabilities": {"tools": {}},
                        "serverInfo": {"name": "tether-preview", "version": "1"},
                    }
                elif method == "ping":
                    reply["result"] = {}
                elif method == "tools/list" and initialized:
                    reply["result"] = {"tools": TOOLS}
                elif method == "tools/call" and initialized:
                    reply["result"] = agent.call(params)
                else:
                    reply["error"] = {"code": -32601, "message": "Method unavailable."}
                self.wfile.write(json.dumps(reply).encode() + b"\n")
        except (ValueError, RecursionError, OSError):
            return
        finally:
            if initialized:
                with agent.condition:
                    agent.connected -= 1
                    agent.condition.notify_all()


def stdio():
    """For guests without the native tether-mcp binary. Never auto-launch a host."""
    parser = argparse.ArgumentParser(prog="tether-preview mcp")
    parser.add_argument("--socket", required=True, type=Path)
    address = parser.parse_args(sys.argv[2:]).socket
    try:
        folder = address.parent.lstat()
        info = address.lstat()
        if (address.name != SOCKET_NAME or not address.parent.name.startswith(DIRECTORY_PREFIX)
                or not stat.S_ISSOCK(info.st_mode) or not stat.S_ISDIR(folder.st_mode)
                or any(item.st_uid != os.geteuid() or item.st_mode & 0o077 for item in (folder, info))):
            parser.error("Use this preview's private agent socket.")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.connect(str(address))
            with sock.makefile("rb") as replies:
                while line := sys.stdin.buffer.readline(LINE_LIMIT + 1):
                    if len(line) > LINE_LIMIT or not line.endswith(b"\n"):
                        break
                    message = json.loads(line)
                    sock.sendall(line)
                    if isinstance(message, dict) and "id" in message:
                        response = replies.readline()
                        if not response:
                            break
                        sys.stdout.buffer.write(response)
                        sys.stdout.buffer.flush()
    except (ValueError, OSError, RecursionError):
        parser.exit(1, "Tether Preview: check the running preview and its socket.\n")
