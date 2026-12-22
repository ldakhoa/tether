r"""Compare how fast a lease gets a device from a recipe and from a saved device. Python 3.9+.

    python3 -I Tools/BaselineTiming/measure.py --hub http://127.0.0.1:48641 --pool <pool> \
        --platform ios --recipe phone@1 --saved shop@1 --output timing.json

One disposable worker at a time joins the hub, one `tether-fleet device connect` books it, and the
time from starting that command until the device is held is measured. Three ways, in turn, so that
a slow minute of the Mac touches all of them alike:

  cold recipe   a fresh device, booted by the lease
  cold copy     a copy of the saved device, booted by the lease
  warm copy     a copy of the saved device, booted before the lease

See README.md for how to run it.
"""

import argparse
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

WAYS = ["cold recipe", "cold copy", "warm copy"]
MB = 1024 * 1024
NAME = "baseline-timing"


def run(*command, timeout=120, env=None):
    return subprocess.run(command, capture_output=True, text=True, timeout=timeout, env=env)


def percentile(values, share):
    """The smallest value that at least `share` of all values do not exceed."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(share * len(ordered)) - 1)]


def footprints():
    """phys_footprint in MB per process, as the MEM column of top reports it."""
    text = run("/usr/bin/top", "-l", "1", "-n", "100000", "-stats", "pid,mem").stdout
    units = {"B": 1 / MB, "K": 1 / 1024, "M": 1, "G": 1024}
    sizes = {}
    for line in text.splitlines():
        match = re.match(r"\s*(\d+)\s+(\d+(?:\.\d+)?)([BKMG])[+-]?\s*$", line)
        if match:
            sizes[int(match.group(1))] = float(match.group(2)) * units[match.group(3)]
    return sizes


def guest_memory(device):
    """MB used by the device's own processes, or None when they were not found."""
    children, queue = {}, []
    for line in run("/bin/ps", "-axo", "pid=,ppid=,command=").stdout.splitlines():
        pid, parent, command = line.split(None, 2)
        children.setdefault(int(parent), []).append(int(pid))
        if device in command and ("launchd_sim" in command or "qemu-system" in command):
            queue.append(int(pid))
    if not queue:
        return None
    sizes, seen = footprints(), set()
    while queue:
        pid = queue.pop()
        if pid not in seen:
            seen.add(pid)
            queue.extend(children.get(pid, []))
    return round(sum(sizes.get(pid, 0.0) for pid in seen))


class Worker:
    """One `tether serve` that offers one disposable device and ends after its lease."""

    def __init__(self, options, baseline, warm, folder):
        self.log = folder / "events"
        command = [
            options.tether, "serve", "--json", "--detached", "--port", "0", "--allow", "all",
            "--hub", options.hub, "--state-dir", str(folder / "s"), "--socket", str(folder / "k"),
            "--fleet-agent-access", "--fleet-agents-only",
            "--fleet-worker-pool", str(options.pool), "--fleet-baseline", baseline,
        ]
        if warm:
            command += ["--fleet-worker-warm", "--fleet-worker-idle", "1h"]
        environment = {key: value for key, value in os.environ.items() if not key.startswith("TETHER_")}
        environment["TETHER_HUB_TOKEN"] = options.host_token
        self.began = time.monotonic()
        with self.log.open("wb") as out:
            self.process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=out, stderr=out,
                                            env=environment)

    def events(self):
        found = {}
        for line in self.log.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
                found[event["event"]] = event
            except (ValueError, KeyError, TypeError):
                continue
        return found

    def wait(self, wanted, limit):
        """The event `wanted`, or None when the worker ended or did not say it in time."""
        end = time.monotonic() + limit
        while time.monotonic() < end:
            ended = self.process.poll() is not None
            event = self.events().get(wanted)
            if event or ended:
                return event
            time.sleep(0.1)
        return None

    def end(self):
        """Waits for the worker to delete its device; asks it to stop when no lease did."""
        try:
            self.process.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.process.terminate()
            # Never killed: a killed worker could not delete its device.
            self.process.wait()
        return "retired" in self.events()


def attempt(options, way, folder):
    """One worker and one lease. Returns the row, with `failed` when anything went wrong."""
    warm = way == "warm copy"
    row = {"way": way}
    worker = Worker(options, options.recipe if way == "cold recipe" else options.saved, warm, folder)
    environment = {key: value for key, value in os.environ.items() if not key.startswith("TETHER_")}
    environment["TETHER_HUB_API_TOKEN"] = options.device_token
    try:
        # A warm device is measured once it has become quiet, as one that waited for a lease is.
        if not worker.wait("settle_ended" if warm else "started", 900):
            row["failed"] = "the worker did not offer a device"
            return row
        row["offered_seconds"] = round(time.monotonic() - worker.began, 1)
        copied = worker.events().get("baseline_copied")
        if copied:
            row["copy_ms"], row["cloned"] = int(copied["copy_ms"]), copied["cloned"] == "true"
        time.sleep(options.pause)
        began = time.monotonic()
        held = run(options.fleet, "device", "connect", NAME, "--hub", options.hub, "--platform", options.platform,
                   "--boot", "--wait", "300", "--lease-seconds", "600", "--json", timeout=700, env=environment)
        seconds = time.monotonic() - began
        if held.returncode != 0:
            row["failed"] = f"device connect ended with status {held.returncode}"
            return row
        device = worker.events().get("provisioned", {}).get("device")
        row["attached_seconds"] = round(seconds, 2)
        row["guest_mb"] = guest_memory(device) if device else None
        if row["guest_mb"] is None:
            row["failed"] = "the guest's processes were not found"
        return row
    finally:
        run(options.fleet, "device", "disconnect", NAME, env=environment)
        if not worker.end():
            row["failed"] = "the worker did not confirm that it deleted its device"


def summary(rows):
    """One line per way, each complete: a way without a single success has no line to show."""
    lines = []
    for way in WAYS:
        mine = [row for row in rows if row["way"] == way]
        good = [row for row in mine if "failed" not in row]
        if not good:
            return None
        attached = [row["attached_seconds"] for row in good]
        lines.append({
            "way": way, "leases": len(mine), "failed": len(mine) - len(good),
            "attached_p50": percentile(attached, 0.5), "attached_p90": percentile(attached, 0.9),
            "offered_p50": percentile([row["offered_seconds"] for row in good], 0.5),
            "guest_mb_p50": percentile([row["guest_mb"] for row in good], 0.5),
        })
    return lines


def table(lines):
    text = ["| Way | Leases | Failed | Booking to held, p50 (s) | p90 (s) | Worker start to offered, p50 (s) | Guest memory, p50 (MB) |",
            "| --- | --- | --- | --- | --- | --- | --- |"]
    for line in lines:
        text.append("| " + " | ".join(str(value) for value in line.values()) + " |")
    return "\n".join(text)


def parse():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--hub", required=True, help="a hub on this Mac with no other device")
    parser.add_argument("--pool", required=True, type=Path)
    parser.add_argument("--platform", required=True, choices=["ios", "android"])
    parser.add_argument("--recipe", required=True, help="the baseline the saved device was prepared from")
    parser.add_argument("--saved", required=True, help="the saved device")
    parser.add_argument("--count", type=int, default=10, help="leases of each way")
    parser.add_argument("--pause", type=float, default=5, help="seconds between the offer and the booking")
    parser.add_argument("--tether", default="Core/build/tether", type=os.path.abspath)
    parser.add_argument("--fleet", default="Core/build/tether-fleet", type=os.path.abspath)
    parser.add_argument("--output", required=True, type=Path)
    options = parser.parse_args()
    if not re.fullmatch(r"http://(127\.0\.0\.1|localhost)(:\d+)?", options.hub):
        parser.error("--hub must be a hub on this Mac: other people's leases would be measured too")
    if options.count < 1:
        parser.error("--count must be at least 1")
    for name in ("host_token", "device_token"):
        value = os.environ.get("TIMING_" + name.upper())
        if not value:
            parser.error(f"set TIMING_{name.upper()}")
        setattr(options, name, value)
    return options


def main():
    options = parse()
    rows = []
    # Socket paths must stay short.
    root = Path(tempfile.mkdtemp(prefix="bt", dir="/private/tmp"))
    try:
        for number in range(1, options.count + 1):
            for index, way in enumerate(WAYS):
                folder = root / f"{number}-{index}"
                folder.mkdir(mode=0o700)
                (folder / "s").mkdir(mode=0o700)
                row = attempt(options, way, folder)
                rows.append(row)
                print(f"{number}/{options.count} {way}: {row.get('failed') or str(row['attached_seconds']) + ' s'}",
                      file=sys.stderr, flush=True)
                if row.get("failed", "").startswith("the worker did not confirm"):
                    sys.exit(f"Stopped. Inspect {folder} before running again: a device may be left there.")
                shutil.rmtree(folder)
    finally:
        lines = summary(rows)
        options.output.write_text(json.dumps({"rows": rows, "summary": lines}, indent=2) + "\n")
        if root.exists() and not any(root.iterdir()):
            root.rmdir()
    if lines is None:
        sys.exit("At least one way never succeeded, so there is no table. See the rows in the output file.")
    print(table(lines))


if __name__ == "__main__":
    main()
