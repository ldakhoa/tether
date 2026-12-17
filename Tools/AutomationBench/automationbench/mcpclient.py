"""A minimal MCP client over a stdio subprocess, with a timeout per call."""

import json
import os
import queue
import subprocess
import threading
import time


class McpError(RuntimeError):
    pass


class ToolResult:
    """One tool call's answer: the client-side round trip, the text blocks and the parsed JSON."""

    def __init__(self, elapsed_ms, is_error, texts, size):
        self.elapsed_ms = elapsed_ms
        self.is_error = is_error
        self.texts = texts
        self.size = size
        self._data = None

    @property
    def text(self):
        return "\n".join(self.texts)

    @property
    def data(self):
        """The first text block parsed as a JSON object, or an empty dict."""
        if self._data is None:
            self._data = {}
            if self.texts:
                try:
                    parsed = json.loads(self.texts[0])
                    if isinstance(parsed, dict):
                        self._data = parsed
                except ValueError:
                    pass
        return self._data


class McpClient:
    def __init__(self, command, env=None, device=None, name="", timeout=60.0):
        self.name = name
        self.device = device
        self.timeout = timeout
        self.sequence = 0
        self._lines = queue.Queue()
        self.process = subprocess.Popen(
            [command], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env={**os.environ, "TETHER_MCP_NO_LAUNCH": "1", **(env or {})}, bufsize=0,
        )
        self.pid = self.process.pid
        threading.Thread(target=self._pump, daemon=True).start()

    def _pump(self):
        for raw in iter(self.process.stdout.readline, b""):
            self._lines.put(raw)
        self._lines.put(None)

    def close(self):
        try:
            self.process.stdin.close()
            self.process.wait(timeout=3)
        except (subprocess.TimeoutExpired, OSError):
            self.process.terminate()
            try:
                self.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.process.kill()
        finally:
            try:
                self.process.stdout.close()
            except OSError:
                pass

    def _send(self, method, params, notify=False):
        request = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            self.sequence += 1
            request["id"] = self.sequence
        self.process.stdin.write(json.dumps(request, separators=(",", ":")).encode() + b"\n")
        self.process.stdin.flush()

    def request(self, method, params):
        self._send(method, params)
        deadline = time.monotonic() + self.timeout
        while True:
            remaining = deadline - time.monotonic()
            try:
                raw = self._lines.get(timeout=max(remaining, 0.001))
            except queue.Empty:
                raise McpError(f"no response to {method} within {self.timeout:.0f} s")
            if raw is None:
                raise McpError("MCP connection closed")
            try:
                response = json.loads(raw)
            except ValueError:
                continue
            if response.get("id") == self.sequence:
                if "error" in response:
                    raise McpError(str(response["error"])[:500])
                return response.get("result", {}), len(raw)

    def initialize(self):
        self.request("initialize", {
            "protocolVersion": "2025-06-18",
            "clientInfo": {"name": "AutomationBench", "version": "1"},
            "capabilities": {},
        })
        self._send("notifications/initialized", {}, notify=True)

    def tool(self, name, **arguments):
        """Call a tool on the bench device. Never raises for a failed call: `is_error` says so."""
        if self.device and "device" not in arguments:
            arguments = {"device": self.device, **arguments}
        start = time.perf_counter_ns()
        try:
            result, size = self.request("tools/call", {"name": name, "arguments": arguments})
        except McpError as error:
            elapsed = (time.perf_counter_ns() - start) / 1e6
            return ToolResult(elapsed, True, [str(error)], 0)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        texts = [c.get("text", "") for c in result.get("content", []) if c.get("type") == "text"]
        return ToolResult(elapsed, bool(result.get("isError")), texts, size)
