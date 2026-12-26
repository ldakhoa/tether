"""Measure a confirmed change in the RouteStudy simulator fixture. Python 3.9+."""

import argparse
import contextlib
import http.client
import json
import math
import os
from pathlib import Path
import plistlib
import re
import statistics
import subprocess
import tempfile
import time
from urllib.parse import urlsplit


BUNDLE = "com.example.RouteStudy"
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"
NAMES = ["Compose", "Save draft", "Preview", "Undo", "Copy link", "Archive"]


def simctl(*args):
    return subprocess.check_output(["xcrun", "simctl", *args], text=True).strip()


def install(device):
    with tempfile.TemporaryDirectory() as tmp:
        app = Path(tmp, "RouteStudy.app")
        app.mkdir()
        scene = {"UISceneConfigurationName": "Default", "UISceneDelegateClassName": "RouteStudy.SceneDelegate"}
        plist = {
            "CFBundleIdentifier": BUNDLE,
            "CFBundleExecutable": "RouteStudy",
            "CFBundleName": "RouteStudy",
            "CFBundleVersion": "1",
            "CFBundleShortVersionString": "1.0",
            "CFBundlePackageType": "APPL",
            "UILaunchScreen": {},
            "UIDeviceFamily": [1],
            "CFBundleSupportedPlatforms": ["iPhoneSimulator"],
            "MinimumOSVersion": "26.0",
            "UIApplicationSceneManifest": {
                "UIApplicationSupportsMultipleScenes": False,
                "UISceneConfigurations": {"UIWindowSceneSessionRoleApplication": [scene]},
            },
            "UISupportedInterfaceOrientations": ["UIInterfaceOrientationPortrait"],
        }
        (app / "Info.plist").write_bytes(plistlib.dumps(plist))
        subprocess.run([
            "xcrun", "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-j", "4",
            "-target", "arm64-apple-ios26.0-simulator", "-module-name", "RouteStudy",
            Path(__file__).with_name("RouteStudy.swift"), "-o", app / "RouteStudy",
        ], check=True)
        subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", app], check=True)
        simctl("install", device, str(app))
        simctl("launch", "--terminate-running-process", device, BUNDLE, "-LabStress")


class MCP:
    def __init__(self, command, device):
        self.device = device
        self.sequence = 0
        self.process = subprocess.Popen(
            [command], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            env={**os.environ, "TETHER_MCP_NO_LAUNCH": "1"},
        )

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            self.process.terminate()
            self.process.wait(timeout=3)
        self.process.stdout.close()

    def request(self, method, params, notify=False):
        self.sequence += 1
        request = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            request["id"] = self.sequence
        print(json.dumps(request, separators=(",", ":")), file=self.process.stdin, flush=True)
        if notify:
            return
        for line in self.process.stdout:
            response = json.loads(line)
            if response.get("id") == self.sequence:
                if "error" in response:
                    raise RuntimeError(response["error"])
                return response["result"]
        raise RuntimeError("MCP connection closed")

    def text(self, name, **arguments):
        result = self.request("tools/call", {"name": name, "arguments": {"device": self.device, **arguments}})
        if result.get("isError"):
            raise RuntimeError(result["content"])
        return result["content"][0]["text"]

    def call(self, name, **arguments):
        return json.loads(self.text(name, **arguments))

    def initialize(self):
        self.request("initialize", {
            "protocolVersion": "2025-06-18",
            "clientInfo": {"name": "TapTiming", "version": "1"},
            "capabilities": {},
        })
        self.request("notifications/initialized", {}, notify=True)

    def prepare(self):
        self.initialize()
        return self.read_controls()

    def read_controls(self):
        elements = self.call("describe_ui", refs=True, format="json")["elements"]
        self.handles = {e.get("identifier"): e.get("ref") for e in elements}
        controls = {e.get("identifier"): e.get("label") for e in elements}
        if any(controls.get(f"c{i}") != name for i, name in enumerate(NAMES)):
            raise RuntimeError("Expected the RouteStudy controls in the foreground")
        return controls["status"]

    def target(self, index, by_ref):
        if by_ref:
            self.read_controls()
            return {"ref": self.handles[f"c{index}"]}
        return {"identifier": f"c{index}"}

    def tap(self, target, expected, full):
        reply = self.call(
            "tap", **target, return_ui=full, format="json",
            wait_for={"identifier": "status", "label": expected, "timeout_ms": 3000},
        )
        if full:
            labels = {node.get("label") for node in reply["ui"]["elements"]}
            if not labels.issuperset([*NAMES, expected]):
                return False
        return expected in reply["wait_for"]


class Driver:
    def __init__(self, url, mobile_tap):
        self.mobile_tap = mobile_tap
        session = urlsplit(url)
        if (session.scheme != "http" or session.hostname not in ("localhost", "127.0.0.1", "::1")
                or not re.fullmatch(r"/session/[a-zA-Z0-9-]+", session.path)):
            raise ValueError("Use a loopback URL for the test simulator's open /session/<id>")
        self.connection = http.client.HTTPConnection(session.hostname, session.port, timeout=15)
        self.path = session.path

    def close(self):
        self.connection.close()

    def call(self, route, arguments=None):
        body = None if arguments is None else json.dumps(arguments)
        self.connection.request("GET" if body is None else "POST", self.path + route, body,
                                {"Content-Type": "application/json"})
        response = self.connection.getresponse()
        value = json.loads(response.read())["value"]
        if response.status >= 400:
            raise RuntimeError(value)
        return value

    def find(self, identifier):
        result = self.call("/element", {"using": "accessibility id", "value": identifier})
        return "/element/" + (result.get(ELEMENT) or result["ELEMENT"])

    def prepare(self):
        self.status = self.find("status") + "/attribute/label"
        self.handles = []
        for i, label in enumerate(NAMES):
            handle = self.find(f"c{i}")
            self.handles.append(handle)
            if self.call(handle + "/attribute/label") != label:
                raise RuntimeError("Expected the RouteStudy controls in the foreground")
        return self.call(self.status)

    def target(self, index, by_ref):
        return self.handles[index] if by_ref else f"c{index}"

    def tap(self, target, expected, full):
        deadline = time.monotonic() + 3
        if isinstance(target, dict):
            if self.mobile_tap:
                self.call("/execute/sync", {"script": "mobile: tap", "args": [target]})
            else:
                self.call("/wda/tap", target)
        else:
            handle = target if target.startswith("/element/") else self.find(target)
            self.call(handle + "/click", {})
        while True:
            if full:
                page = self.call("/source")
                matches = all(label in page for label in [*NAMES, expected])
            else:
                matches = self.call(self.status) == expected
            if matches:
                return True
            if time.monotonic() >= deadline:
                return False
            time.sleep(.008)


def measure(client, events, count, reverse, full, by_ref, coordinates):
    start = client.prepare()
    match = re.fullmatch(r"Step (\d+)(?: c[0-9])?", start)
    if not match:
        raise RuntimeError("Expected a RouteStudy step counter")
    samples, totals = [], []
    for k in range(-1, count):
        index = (5 * k + 2 + (3 if reverse else 0)) % 6
        step = int(match[1]) + k + 2
        before = events.stat().st_size
        expected = f"Step {step} c{index}"
        begin = time.perf_counter_ns()
        # The six buttons span the view with 20 pt margins, starting at y = 130.
        target = {"x": 201, "y": 154 + 61 * index} if coordinates else client.target(index, by_ref)
        t = time.perf_counter_ns()
        confirmed = client.tap(target, expected, full)
        end = time.perf_counter_ns()
        with events.open("rb") as stream:
            stream.seek(before)
            observed = [line.decode().split()[1:] for line in stream]
        wanted = [[event, str(step), str(index)] for event in ("tap", "state")]
        if not confirmed or observed != wanted:
            raise RuntimeError(f"Failed step {step}. Check RouteStudy before sending any further input.")
        if k >= 0:
            samples.append((end - t) / 1e6)
            totals.append((end - begin) / 1e6)
    return samples, totals


def measure_sequences(client, events, count, reverse, stream=None):
    """Check each transition, request the full screen only at step six."""
    start = client.prepare()
    if not re.fullmatch(r"Step (\d+)(?: c[0-9])?", start):
        raise RuntimeError("Expected a RouteStudy step counter")
    step = int(start.split()[1])
    order = [(5 * j + 2 + (3 if reverse else 0)) % 6 for j in range(6)]
    samples = []
    for k in range(-1, count):
        steps = []
        for j, index in enumerate(order):
            condition = {"identifier": "status", "label": f"Step {step + j + 1} c{index}", "timeout_ms": 3000}
            arguments = {"identifier": f"c{index}", "format": "json"}
            steps.append({"tool": "tap", "arguments": arguments, "wait_for": condition})
        offset = events.stat().st_size
        begin = time.perf_counter_ns()
        if isinstance(client, Driver):
            for j, action in enumerate(steps):
                if not client.tap(action["arguments"]["identifier"], action["wait_for"]["label"], j == 5):
                    raise RuntimeError(f"Failed driver step {step + j + 1}")
        else:
            if stream is None:
                reply = client.call("batch", steps=steps, return_ui=True)
            else:
                for j, action in enumerate(steps):
                    action["arguments"].update(wait_for=action.pop("wait_for"), return_ui=j == 5)
                    print(json.dumps(action), file=stream.stdin, flush=True)
                    result = json.loads(stream.stdout.readline())
                    if result.get("isError"):
                        raise RuntimeError(result["content"])
                    reply = json.loads(result["content"][0]["text"])
            labels = {e.get("label") for e in reply["ui"]["elements"]}
            if not labels.issuperset([*NAMES, f"Step {step + 6} c{order[-1]}"]):
                raise RuntimeError("Incomplete or stale final screen")
        end = time.perf_counter_ns()
        with events.open("rb") as log:
            log.seek(offset)
            observed = [line.decode().split()[1:] for line in log]
        expected = [[event, str(step + j + 1), str(index)]
                    for j, index in enumerate(order) for event in ("tap", "state")]
        if observed != expected:
            raise RuntimeError("Unexpected input or state sequence")
        step += 6
        if k >= 0:
            samples.append((end - begin) / 1e6)
    return samples


@contextlib.contextmanager
def stream_client(path, device):
    if not path:
        yield None
        return
    process = subprocess.Popen([path, "replay", "-", "--stream", "--device", device],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                               env={**os.environ, "TETHER_MCP_NO_LAUNCH": "1"})
    try:
        yield process
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait()
        process.stdout.close()
    if process.returncode:
        raise RuntimeError("Streaming replay failed")


def check_freshness(client, events):
    """Check direct returns, a deliberately late update and rejection of pre-change handles."""
    client.initialize()
    controls = NAMES + ["Cancel", "Export PDF", "Edit", "Edit"]
    for index in [*range(6), 6]:
        step = int(client.read_controls().split()[1]) + 1
        expected = f"Step {step} c{index}"
        stale = client.handles["c2"]
        before = events.stat().st_size
        # Only Cancel defers its state change (450 ms in the stress fixture).
        options = {} if index != 6 else {"wait_for": {"identifier": "status", "label": expected}}
        result = client.call(
            "tap", ref=client.handles[f"c{index}"], return_ui=True, format="json", **options
        )
        elements = result["ui"]["elements"]
        refs = {item.get("ref") for item in elements}
        if None in refs or len(refs) != len(elements):
            raise RuntimeError("Missing or duplicate UI ref")
        for i, label in enumerate(controls):
            matches = [item for item in elements if item.get("identifier") == f"c{i}"]
            if len(matches) != 1 or matches[0].get("label") != label or not matches[0]["enabled"]:
                raise RuntimeError(f"Missing, disabled or duplicate control c{i}")
        if [e.get("label") for e in elements if e.get("identifier") == "status"] != [expected]:
            raise RuntimeError(f"Expected the new state {expected} in the first response")
        with events.open("rb") as log:
            log.seek(before)
            if [line.decode().split()[1:] for line in log] != [
                [event, str(step), str(index)] for event in ("tap", "state")
            ]:
                raise RuntimeError("Unexpected input or state change")
    before = events.stat().st_size
    try:
        client.text("tap", ref=stale)
    except RuntimeError as error:
        if "stale_ref:" not in str(error):
            raise
    else:
        raise RuntimeError("Accepted an obsolete ref")
    time.sleep(.15)
    if events.stat().st_size != before:
        raise RuntimeError("Unexpected touch after stale ref rejection")
    print("Passed six immediate reads, delayed Cancel and stale ref rejection")


def first_response(client, handle, inline):
    if inline:
        return client.call("tap", ref=handle, return_ui=True, format="json")["ui"]["elements"]
    client.text("tap", ref=handle)
    return client.call("describe_ui", refs=True, format="json")["elements"]


def check_web_overlay(client):
    """Turn a warm native screen into a web page without removing the underlying buttons."""
    client.initialize()
    lines = ["Export options", "Document title", "Include footnotes", "Use portrait layout",
             "Include page numbers", "Page order", "Use color", "Paper size"]
    before, after = ["Awaiting confirmation", "Confirm export"], ["Export complete", "Exported"]

    def verify(items, done):
        labels = [e.get("label") for e in items]
        wanted, obsolete = (after, before) if done else (before, after)
        wrong = [s for s in lines + wanted if labels.count(s) != 1]
        old = [s for s in obsolete if s in labels]
        covered = [e["identifier"] for e in items if re.fullmatch(r"c[0-9]", e.get("identifier") or "")]
        if wrong or old or covered:
            raise RuntimeError(f"Missing or duplicate {wrong}, obsolete {old}, covered buttons {covered}")
        button = next(e for e in items if e.get("label") == wanted[1])
        if button["role"] != "Button" or button["enabled"] != (not done):
            raise RuntimeError("Incorrect export button state")
        return button["ref"]

    for inline in (True, False):
        simctl("launch", "--terminate-running-process", client.device, BUNDLE, "-LabStress", "-LabWeb")
        client.text("wait_for", identifier="c7", timeout_ms=12000)
        if client.read_controls() != "Step 0" or not client.tap({"ref": client.handles["c0"]}, "Step 1 c0", True):
            raise RuntimeError("Expected the initial native transition")
        client.read_controls()

        ref = verify(first_response(client, client.handles["c7"], inline), False)
        verify(first_response(client, ref, inline), True)
        print("Passed overlay", "return_ui" if inline else "tap then describe_ui")


def check_webview(client):
    """Use the bundled Lakeside page. Inspect the first response without retrying in the client."""
    labels = [
        "Check in after 3 pm", "The key is in the lockbox by the dock.",
        "Quiet after 10 pm", "Sound carries across the water.",
        "Boats back by dusk", "Life jackets hang in the boathouse.",
        "Leave the stove cold", "Let the fire burn out before you go.",
    ]
    before = ["Please read and agree before you arrive.", "I agree"]
    after = ["Thanks. See you at the lake.", "Agreed"]

    def ref(elements, key, value):
        matches = [e for e in elements if e.get(key) == value]
        if len(matches) != 1:
            raise RuntimeError(f"Expected one {value}, got {len(matches)}")
        return matches[0]["ref"]

    def verify(elements, agreed):
        wanted, obsolete = (after, before) if agreed else (before, after)
        visible = [e.get("label") for e in elements]
        if any(visible.count(s) != 1 for s in labels + wanted) or any(s in visible for s in obsolete):
            raise RuntimeError("Missing, duplicate or stale WebKit content")
        button = next(e for e in elements if e.get("label") == wanted[1])
        if button["role"] != "Button" or button["enabled"] != (not agreed):
            raise RuntimeError("Incorrect web button state")

    client.initialize()
    simctl("launch", "--terminate-running-process", client.device, "com.example.LakesideDemo",
           "-LakesideSignedIn", "YES", "-LakesideLanguage", "en")
    client.text("wait_for", identifier="save_favorite", timeout_ms=12000)
    back = {
        "identifier": "back",
        "wait_for": {"identifier": "house_rules"},
        "return_ui": True,
        "format": "json",
    }
    home = client.call("tap", **back)
    for inline in (True, False):
        opened = first_response(client, ref(home["ui"]["elements"], "identifier", "house_rules"), inline)
        verify(opened, False)
        changed = first_response(client, ref(opened, "label", "I agree"), inline)
        verify(changed, True)
        home = client.call("tap", **back)
        if any(e.get("label") in labels + before + after for e in home["ui"]["elements"]):
            raise RuntimeError("WebKit content survived navigation away from the page")
        print("Passed", "return_ui" if inline else "tap then describe_ui")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", help="Booted TetherTest- simulator UDID")
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--install", action="store_true")
    target.add_argument("--mcp", metavar="TETHER_MCP_PATH")
    target.add_argument("--driver", metavar="SESSION_URL")
    parser.add_argument("--count", type=int, default=20)
    parser.add_argument("--second-block", action="store_true")
    parser.add_argument("--full-ui", action="store_true")
    parser.add_argument("--check-freshness", action="store_true", help="Verify immediate and delayed UIKit updates")
    parser.add_argument("--check-web-overlay", action="store_true", help="Open a web page over native controls")
    parser.add_argument("--check-webview", action="store_true", help="Verify the first read on the Lakeside demo page")
    parser.add_argument("--sequence", action="store_true", help="Verify six ID taps with a final full screen")
    parser.add_argument("--stream-cli", metavar="TETHER_PATH", help="Use streaming replay for the sequence")
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument("--by-ref", action="store_true", help="Use a known handle")
    selector.add_argument("--coordinates", action="store_true", help="Use known fixture coordinates")
    parser.add_argument("--mobile-tap", action="store_true", help="Send coordinates via the mobile: tap extension")
    args = parser.parse_args()
    devices = json.loads(simctl("list", "devices", "-j"))["devices"]
    if not any(d["name"].startswith("TetherTest-") and d["state"] == "Booted" and d["udid"] == args.device
               for group in devices.values() for d in group):
        parser.error("Choose a booted simulator reserved for testing")
    if args.mobile_tap and not (args.driver and args.coordinates):
        parser.error("--mobile-tap requires --driver and --coordinates")
    if args.stream_cli and not (args.sequence and args.mcp):
        parser.error("--stream-cli requires --mcp and --sequence")
    checks = [args.check_freshness, args.check_webview, args.check_web_overlay]
    if args.sequence and (args.install or args.by_ref or args.coordinates or args.full_ui):
        parser.error("--sequence uses its own selectors and final UI check")
    if any(checks) and (sum(checks) > 1 or not args.mcp or args.sequence or args.by_ref
                        or args.coordinates or args.full_ui):
        parser.error("use one check with --mcp and no selector, sequence or screen options")
    if args.check_webview or args.check_web_overlay:
        with contextlib.closing(MCP(args.mcp, args.device)) as client:
            return check_webview(client) if args.check_webview else check_web_overlay(client)
    if args.install:
        return install(args.device)
    if not 1 <= args.count <= 1000:
        parser.error("--count must be between 1 and 1000")
    events = Path(simctl("get_app_container", args.device, BUNDLE, "data"), "Documents", "bench.events")
    client = MCP(args.mcp, args.device) if args.mcp else Driver(args.driver, args.mobile_tap)
    with contextlib.closing(client):
        if args.check_freshness:
            return check_freshness(client, events)
        if args.sequence:
            with stream_client(args.stream_cli, args.device) as stream:
                samples = measure_sequences(client, events, args.count, args.second_block, stream)
        else:
            samples, totals = measure(client, events, args.count, args.second_block, args.full_ui,
                                      args.by_ref, args.coordinates)
    p95 = sorted(samples)[math.ceil(.95 * len(samples)) - 1]
    report = {"p50_ms": statistics.median(samples), "p95_ms": p95, "samples_ms": samples}
    if args.by_ref and args.mcp:
        report["including_ref_read_ms"] = totals
    print(json.dumps(report))


if __name__ == "__main__":
    main()
