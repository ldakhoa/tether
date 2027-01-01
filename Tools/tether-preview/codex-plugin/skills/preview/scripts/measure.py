"""Read visible Duo control bounds from one explicitly selected browser preview.

Print geometry for check_tether_layout. This helper has no HTTP client. It uses
the cached Tether Preview program on the same computer as the simulator.
"""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys

SCRIPTS = Path(__file__).resolve().parent
PROFILES = json.loads((SCRIPTS / "profiles.json").read_text(encoding="utf-8"))["profiles"]
KEYS = ("x", "y", "width", "height")


class MeasurementError(Exception):
    """Messages contain no app data or paths."""


def prepared_program():
    helper = SCRIPTS / "prepare.py"
    # A measurement must never trigger a build or download.
    result = subprocess.run([sys.executable, "-I", str(helper), "--cached-only"], check=True,
                            capture_output=True, text=True, timeout=30)
    path = Path(result.stdout.strip())
    if not path.is_absolute() or path.name != "tether-preview" or not path.is_file():
        raise MeasurementError("The cached preview is unavailable.")
    return str(path)


def read_tool(program, socket, name, arguments):
    if name not in ("list_devices", "get_device_settings", "describe_ui"):
        raise MeasurementError("Only read-only measurements are supported.")
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "tether-layout-reader", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": name, "arguments": arguments}},
    ]
    reply = subprocess.run([sys.executable, "-I", program, "mcp", "--socket", socket],
                           input="".join(json.dumps(m) + "\n" for m in messages),
                           text=True, capture_output=True, check=True, timeout=20)
    first, second = map(json.loads, reply.stdout.splitlines())
    if (first["id"] != 1 or first["result"]["serverInfo"]["name"] != "tether-preview"
            or second["id"] != 2 or second["result"].get("isError")):
        raise MeasurementError("Keep the selected Tether browser app visible and try again.")
    return json.loads(second["result"]["content"][0]["text"])


def selected(call):
    devices = call("list_devices", {"state": "booted", "format": "json"})["devices"]
    chosen = [d for d in devices if d.get("selected") is True]
    if len(chosen) != 1 or chosen[0].get("kind") != "simulator" or chosen[0].get("state") != "booted":
        raise MeasurementError("Select one booted browser simulator.")
    return chosen[0]["id"]


def capture(call, device, display):
    args = {"device": device, "format": "json"}
    status = call("get_device_settings", args)["settings"].get("display", {})
    if status.get("supported") is not True or "duo-" + str(status.get("value")) != display:
        raise MeasurementError("Select the requested iPhone Duo display before measuring.")
    snap = call("describe_ui", dict(args, interactive_only=True))
    profile = PROFILES[display]
    if snap["screen"] != {key: profile[key] for key in ("width", "height")}:
        raise MeasurementError("The browser viewport differs from this Tether profile.")
    if snap.get("omitted") or not snap["root"]["children"]:
        raise MeasurementError("The visible control list is incomplete or empty.")
    return snap["root"]["children"]


def frame(element):
    values = {key: element["frame"][key] for key in KEYS}
    if not all(type(v) in (int, float) and math.isfinite(v) and abs(v) <= 16384 for v in values.values()):
        raise MeasurementError("Unexpected control bounds.")
    if min(values["width"], values["height"]) < 0.001:
        raise MeasurementError("Control dimensions must be positive.")
    return values


def match(inner, cover, indices, subset):
    # Compare locally. Never return names, labels, IDs, values or hashes.
    def key(el):
        return el["role"], el["label"]
    a = list(map(key, inner))
    b = list(map(key, cover))
    if not subset and len(a) != len(b):
        raise MeasurementError("The control count changed. Check each display separately.")
    points = []
    for k in indices:
        tag = a[k]
        if (not isinstance(tag[1], str) or not tag[1].strip()
                or a.count(tag) != 1 or b.count(tag) != 1):
            raise MeasurementError("Controls changed or are ambiguous. Check each display separately.")
        points.append(frame(cover[b.index(tag)]))
    return points


def measure(call, display, indices=None, threshold=None, pause=None):
    dev = selected(call)
    paired = display == "duo-both"
    first = capture(call, dev, "duo-inner" if paired else display)
    use = indices if indices is not None else list(range(1, len(first) + 1))
    if not 1 <= len(use) <= 16 or len(set(use)) != len(use) or not all(1 <= i <= len(first) for i in use):
        raise MeasurementError("Select 1–16 distinct visible controls by their 1-based --indices.")
    pos = [i - 1 for i in use]
    data = {"viewport": display, "rects": [frame(first[i]) for i in pos]}
    if threshold is not None:
        if not 0 < threshold <= 512:
            raise MeasurementError("Choose a minimum size above 0 and at most 512.")
        data["minTarget"] = threshold
    if paired:
        pause()
        if dev != selected(call):
            raise MeasurementError("The selected simulator changed. Start again.")
        cover = capture(call, dev, "duo-cover")
        data["coverRects"] = match(first, cover, pos, indices is not None)
    return data


def pause_for_cover():
    print("Inner measured. In Tether choose Closed, wait for the layout to settle, then press Enter here.",
          file=sys.stderr, flush=True)
    if sys.stdin.readline() != "\n":
        raise MeasurementError("Measurement stopped before the cover was ready.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--socket", required=True, help="Private socket of this preview launched with --agent")
    parser.add_argument("--display", required=True, choices=["duo-inner", "duo-cover", "duo-both"])
    parser.add_argument("--indices", nargs="+", type=int, help="1-based visible control numbers, up to 16")
    parser.add_argument("--min-target", type=float, help="Optional minimum width and height in app units")
    args = parser.parse_args()
    try:
        program = prepared_program()
        def call(name, values):
            return read_tool(program, args.socket, name, values)
        payload = measure(call, args.display, args.indices, args.min_target, pause_for_cover)
        print(json.dumps(payload, allow_nan=False, separators=(",", ":")))
    except MeasurementError as exc:
        sys.exit(str(exc))
    except (ValueError, TypeError, KeyError, AttributeError, IndexError, OSError, subprocess.SubprocessError):
        sys.exit("Could not read this preview. Check the private socket, cache and visible Tether tab.")


if __name__ == "__main__":
    main()
