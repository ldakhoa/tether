"""Count how many iOS simulators this Mac can run at once before memory runs short. Python 3.9+.

Boots the devices in TETHER_SIM_UDIDS one at a time through a boot command (Tether's `tether-sim`),
lets each settle, records memory after each, and stops at the first sign of trouble. Every device
it booted is shut down again before it exits. See README.md for how to run it.
"""

import argparse
import csv
import json
import os
from pathlib import Path
import re
import signal
import statistics
import subprocess
import sys
import time

NORMAL, WARNING, CRITICAL = 1, 2, 4
LEVEL_NAMES = {NORMAL: "normal", WARNING: "warning", CRITICAL: "critical"}
PREFIX = "TetherTest-"
POLL = 5
MB = 1024 * 1024


class Interrupted(Exception):
    pass


class Critical(Exception):
    pass


def run(*command, timeout=60):
    return subprocess.run(command, capture_output=True, text=True, timeout=timeout, check=True).stdout


def pressure_level():
    try:
        return int(run("/usr/sbin/sysctl", "-n", "kern.memorystatus_vm_pressure_level"))
    except (subprocess.SubprocessError, ValueError):
        return NORMAL


def free_percent():
    match = re.search(r"free percentage:\s*(\d+)%", run("/usr/bin/memory_pressure"))
    return int(match.group(1)) if match else None


def swap_used_mb():
    match = re.search(r"used = ([\d.]+)M", run("/usr/sbin/sysctl", "-n", "vm.swapusage"))
    return float(match.group(1)) if match else 0.0


def vm_stat():
    """vm_stat's page counts in MB, by the name vm_stat gives them."""
    text = run("/usr/bin/vm_stat")
    page = int(re.search(r"page size of (\d+) bytes", text).group(1))
    return {
        match.group(1): int(match.group(2)) * page / MB
        for match in re.finditer(r"^(?:Pages )?([A-Za-z -]+?):\s+(\d+)\.$", text, re.MULTILINE)
    }


def memory_used():
    """(used, compressor) in MB. Used is what Activity Monitor calls Memory Used: app memory
    (anonymous pages that are not purgeable), wired memory and the compressor."""
    pages = vm_stat()
    compressor = pages["occupied by compressor"]
    used = pages["Anonymous pages"] - pages["purgeable"] + pages["wired down"] + compressor
    return used, compressor


def disk_free_gb():
    # Simulator data lives in the home folder's volume.
    stat = os.statvfs(os.path.expanduser("~"))
    return stat.f_bavail * stat.f_frsize / 1024**3


def simulators():
    """Every simulator as {udid: (name, state)}."""
    listing = json.loads(run("/usr/bin/xcrun", "simctl", "list", "devices", "-j"))
    return {
        device["udid"]: (device["name"], device["state"])
        for devices in listing["devices"].values()
        for device in devices
    }


def footprints():
    """phys_footprint in MB per process, as the MEM column of top reports it."""
    text = run("/usr/bin/top", "-l", "1", "-n", "100000", "-stats", "pid,mem", timeout=120)
    units = {"B": 1 / MB, "K": 1 / 1024, "M": 1, "G": 1024}
    sizes = {}
    for line in text.splitlines():
        match = re.match(r"\s*(\d+)\s+(\d+(?:\.\d+)?)([BKMG])[+-]?\s*$", line)
        if match:
            sizes[int(match.group(1))] = float(match.group(2)) * units[match.group(3)]
    return sizes


def simulator_footprints(udids):
    """Sums phys_footprint over each simulator's launchd_sim and everything below it."""
    roots, children = {}, {}
    for line in run("/bin/ps", "-axo", "pid=,ppid=,command=").splitlines():
        pid, ppid, command = line.split(None, 2)
        children.setdefault(int(ppid), []).append(int(pid))
        if "launchd_sim" in command:
            for udid in udids:
                if f"/{udid}/" in command:
                    roots[udid] = int(pid)
    sizes = footprints()
    totals = {}
    for udid, root in roots.items():
        seen, queue = set(), [root]
        while queue:
            pid = queue.pop()
            if pid not in seen:
                seen.add(pid)
                queue.extend(children.get(pid, []))
        totals[udid] = sum(sizes.get(pid, 0.0) for pid in seen)
    return totals


def snapshot(run_udids):
    others = [
        f"{name} ({state})"
        for udid, (name, state) in simulators().items()
        if udid not in run_udids and state not in ("Shutdown", "Shutting Down")
    ]
    used, compressor = memory_used()
    return {
        "time": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "pressure": pressure_level(),
        "free_percent": free_percent(),
        "used_mb": round(used),
        "swap_used_mb": round(swap_used_mb()),
        "compressor_mb": round(compressor),
        "disk_free_gb": round(disk_free_gb(), 1),
        "load_average": round(os.getloadavg()[0], 1),
        "other_booted_simulators": others,
    }


def largest_processes(count=10):
    """The processes using the most memory, to say what else the Mac was running."""
    text = run("/usr/bin/top", "-l", "1", "-o", "mem", "-n", str(count), "-stats", "mem,command")
    lines = text.splitlines()
    start = next((i for i, line in enumerate(lines) if line.lstrip().startswith("MEM")), len(lines))
    return [line.strip() for line in lines[start + 1 :] if line.strip()]


def ordinal(number):
    suffix = "th" if 10 <= number % 100 <= 20 else {1: "st", 2: "nd", 3: "rd"}.get(number % 10, "th")
    return f"{number}{suffix}"


class Measurement:
    def __init__(self, arguments, udids):
        self.arguments = arguments
        self.udids = udids
        self.started = []  # every device a boot was started on, to shut down at the end
        self.rows = []
        self.baseline = None
        self.stop = None  # why the run stopped
        self.fit = 0
        self.warning_since = None  # when the current warning began
        self.passing_warnings = 0  # warnings that cleared within --warning-hold

    def log(self, text):
        print(text, file=sys.stderr, flush=True)

    def check_limits(self, during):
        """None while everything is within limits, otherwise why the run must stop."""
        level = pressure_level()
        if level >= CRITICAL:
            self.shutdown_all()
            raise Critical(f"memory pressure critical {during}")
        if level >= WARNING:
            # A warning can flicker for a moment, from this Mac's other work or a boot's burst of
            # reads; one that holds is the Mac running short.
            now = time.monotonic()
            if self.warning_since is None:
                self.warning_since = now
                self.log(f"Memory pressure warning {during}, free {free_percent()}%; watching it.")
            if now - self.warning_since >= self.arguments.warning_hold:
                return f"memory pressure warning {during}"
        elif self.warning_since is not None:
            self.warning_since = None
            self.passing_warnings += 1
            self.log("The warning passed.")
        grown = swap_used_mb() - self.baseline["swap_used_mb"]
        if grown > self.arguments.swap_growth_mb:
            return f"swap grew by {grown:.0f} MB {during}"
        free = disk_free_gb()
        if free < self.arguments.min_disk_gb:
            return f"free disk at {free:.1f} GB {during}"
        return None

    def wait_for_normal(self):
        deadline = time.monotonic() + self.arguments.baseline_wait
        announced = False
        while (level := pressure_level()) != NORMAL:
            if time.monotonic() > deadline:
                raise SystemExit(
                    f"Memory pressure stayed at level {level} for {self.arguments.baseline_wait} s; "
                    "not starting. Run again when the Mac is quieter."
                )
            if not announced:
                self.log("Waiting for memory pressure to return to normal before the baseline...")
                announced = True
            time.sleep(POLL)

    def boot(self, number, udid):
        """Boots one device. Returns (seconds, problem); problem is None when it came up as asked."""
        command = [*self.arguments.boot_command, "boot", udid]
        if self.arguments.mode == "slim":
            command.append("--slim")
        self.started.append(udid)
        start = time.monotonic()
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            while process.poll() is None:
                if time.monotonic() - start > self.arguments.boot_timeout:
                    process.kill()
                    process.wait()
                    return None, f"the {ordinal(number)} boot took over {self.arguments.boot_timeout} s"
                problem = self.check_limits(f"while booting the {ordinal(number)}")
                if problem:
                    process.kill()
                    process.wait()
                    return None, problem
                time.sleep(1)
        except BaseException:
            process.kill()
            process.wait()
            raise
        output, errors = process.communicate()
        seconds = round(time.monotonic() - start, 1)
        if process.returncode != 0:
            detail = (errors or output).strip().splitlines()
            return seconds, f"the {ordinal(number)} boot failed ({detail[-1] if detail else process.returncode})"
        match = re.search(r"^booted .* (slim|full) in ", output, re.MULTILINE)
        if not match:
            raise SystemExit(f"The boot command printed no boot mode:\n{output}")
        if match.group(1) != self.arguments.mode:
            raise SystemExit(
                f"Asked for a {self.arguments.mode} boot, but {udid} came up {match.group(1)}. "
                "Results would be mislabelled, so the run stops here."
            )
        return seconds, None

    def settle(self, number):
        """Waits the settle time, watching the limits. Returns why to stop, or None."""
        end = time.monotonic() + self.arguments.settle
        while time.monotonic() < end:
            problem = self.check_limits(f"after the {ordinal(number)}")
            if problem:
                return problem
            time.sleep(min(POLL, max(0, end - time.monotonic())))
        # A warning still open at the end is watched until it passes or holds.
        while True:
            problem = self.check_limits(f"after the {ordinal(number)}")
            if problem or self.warning_since is None:
                return problem
            time.sleep(1)

    def measure(self):
        cap = min(self.arguments.cap, len(self.udids))
        self.wait_for_normal()
        self.baseline = snapshot(self.udids)
        self.baseline["largest_processes"] = largest_processes()
        self.log(
            f"Baseline: pressure {LEVEL_NAMES.get(self.baseline['pressure'])}, "
            f"{self.baseline['free_percent']}% free, used {self.baseline['used_mb']} MB, "
            f"swap {self.baseline['swap_used_mb']} MB, compressor {self.baseline['compressor_mb']} MB, "
            f"disk {self.baseline['disk_free_gb']} GB, "
            f"other booted simulators: {len(self.baseline['other_booted_simulators'])}"
        )
        self.log(header())
        for number, udid in enumerate(self.udids[:cap], start=1):
            # Never start a boot during a warning: wait for it to pass or to hold. Whatever goes
            # wrong here counts against the device booted last, as it would during its settle.
            during = f"after the {ordinal(number - 1)}" if number > 1 else "before the 1st"
            while True:
                problem = self.check_limits(during)
                if problem or pressure_level() == NORMAL:
                    break
                time.sleep(1)
            if problem:
                self.stop = problem
                self.fit = max(0, number - 2)
                return
            seconds, problem = self.boot(number, udid)
            if problem:
                self.stop = problem
                return
            problem = self.settle(number)
            row = snapshot(self.udids)
            booted = [u for u in self.started if simulators().get(u, ("", ""))[1] == "Booted"]
            sizes = simulator_footprints(booted)
            row.update(
                number=number,
                udid=udid,
                boot_seconds=seconds,
                footprint_mb=round(sizes.get(udid, 0.0)),
                total_footprint_mb=round(sum(sizes.values())),
                swap_growth_mb=round(swap_used_mb() - self.baseline["swap_used_mb"]),
            )
            # Memory Used grew by this much since the previous row: the cost of this simulator
            # as the whole Mac sees it, give or take what else changed meanwhile.
            previous = self.rows[-1]["used_mb"] if self.rows else self.baseline["used_mb"]
            row["used_growth_mb"] = row["used_mb"] - previous
            del row["other_booted_simulators"]
            self.rows.append(row)
            self.log(format_row(row))
            if problem:
                self.stop = problem
                self.fit = number - 1
                return
            self.fit = number
        self.stop = f"the cap of {cap}" if cap == self.arguments.cap else f"no more devices ({cap} given)"

    def shutdown_all(self):
        """Shuts down every device this run started a boot on, all at once. Safe to repeat: a boot
        still under way when it is first called is caught by the next call."""
        if not self.started:
            return
        self.log(f"Shutting down {len(self.started)} simulator(s)...")
        processes = [
            subprocess.Popen(
                ["/usr/bin/xcrun", "simctl", "shutdown", udid], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            )
            for udid in self.started
        ]
        for process in processes:
            try:
                process.wait(timeout=180)
            except subprocess.TimeoutExpired:
                process.kill()

    def result(self):
        line = f"{self.fit} simulator{'s' if self.fit != 1 else ''} fit (stopped by: {self.stop})"
        counted = [row for row in self.rows if row["number"] <= max(self.fit, 1)]
        footprints = [row["footprint_mb"] for row in counted]
        growths = [row["used_growth_mb"] for row in counted]
        return {
            "mode": self.arguments.mode,
            "settle_seconds": self.arguments.settle,
            "cap": self.arguments.cap,
            "warning_hold_seconds": self.arguments.warning_hold,
            "passing_warnings": self.passing_warnings,
            "fit": self.fit,
            "stopped_by": self.stop,
            "summary": line,
            "median_footprint_mb": round(statistics.median(footprints)) if footprints else None,
            "median_used_growth_mb": round(statistics.median(growths)) if growths else None,
            "total_footprint_at_stop_mb": self.rows[-1]["total_footprint_mb"] if self.rows else None,
            "baseline": self.baseline,
            "rows": self.rows,
        }


COLUMNS = [
    ("#", "number", 3),
    ("boot s", "boot_seconds", 7),
    ("pressure", "pressure", 9),
    ("free %", "free_percent", 7),
    ("swap +MB", "swap_growth_mb", 9),
    ("used MB", "used_mb", 8),
    ("used +MB", "used_growth_mb", 9),
    ("compr MB", "compressor_mb", 9),
    ("disk GB", "disk_free_gb", 8),
    ("sim MB", "footprint_mb", 7),
    ("all sims MB", "total_footprint_mb", 12),
]


def header():
    return "  ".join(title.rjust(width) for title, _, width in COLUMNS)


def format_row(row):
    def cell(key):
        value = row.get(key)
        return LEVEL_NAMES.get(value, str(value)) if key == "pressure" else str(value)

    return "  ".join(cell(key).rjust(width) for _, key, width in COLUMNS)


def write_output(path, result):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.suffix == ".csv":
        fields = ["number", "udid", "time", "boot_seconds", "pressure", "free_percent", "swap_used_mb",
                  "swap_growth_mb", "used_mb", "used_growth_mb", "compressor_mb", "disk_free_gb",
                  "load_average", "footprint_mb",
                  "total_footprint_mb"]
        with path.open("w", newline="") as file:
            writer = csv.DictWriter(file, fieldnames=fields, extrasaction="ignore")
            writer.writeheader()
            writer.writerows(result["rows"])
            # The summary goes in a comment line, so the rows still read as plain CSV.
            file.write(f"# {result['summary']}\n")
    else:
        path.write_text(json.dumps(result, indent=2) + "\n")


def parse():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--mode", choices=["full", "slim"], required=True, help="boot every device full or slim")
    parser.add_argument("--settle", type=int, default=60, help="seconds to wait after each boot (default 60)")
    parser.add_argument("--cap", type=int, default=24, help="stop after this many simulators (default 24)")
    parser.add_argument("--boot-timeout", type=int, default=300, help="seconds one boot may take (default 300)")
    parser.add_argument(
        "--warning-hold", type=int, default=10, help="seconds a pressure warning must last to stop the run (default 10)"
    )
    parser.add_argument("--swap-growth-mb", type=int, default=1024, help="stop when swap grows by more (default 1024)")
    parser.add_argument("--min-disk-gb", type=float, default=10, help="stop below this much free disk (default 10)")
    parser.add_argument(
        "--baseline-wait", type=int, default=600, help="seconds to wait for normal pressure first (default 600)"
    )
    parser.add_argument("--output", help="write the results here: .csv for the rows, anything else for JSON")
    parser.add_argument("boot_command", nargs="+", help="the boot command, such as path/to/tether-sim")
    return parser.parse_args()


def main():
    arguments = parse()
    if os.environ.get("TETHER_SIM_HELD") != "1" or os.environ.get("TETHER_HEAVY_HELD") != "1":
        raise SystemExit(
            "Run this inside Scripts/with-simulator.sh --no-boot, wrapped in Scripts/heavy.sh (see README.md)."
        )
    udids = [udid for udid in os.environ.get("TETHER_SIM_UDIDS", "").split(",") if udid]
    if not udids:
        raise SystemExit("TETHER_SIM_UDIDS names no devices.")
    devices = simulators()
    for udid in udids:
        name, state = devices.get(udid, (None, None))
        if name is None or not name.startswith(PREFIX):
            raise SystemExit(f"{udid} is not a {PREFIX} simulator.")
        if state != "Shutdown":
            raise SystemExit(f"{name} is {state}; every device must start shut down.")

    measurement = Measurement(arguments, udids)

    def interrupted(received, _):
        raise Interrupted(signal.Signals(received).name)

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGHUP, interrupted)
    try:
        measurement.measure()
    except Critical as error:
        # check_limits has already shut everything down. The last device started tipped it over.
        measurement.stop = str(error)
    except (KeyboardInterrupt, Interrupted):
        measurement.stop = "interrupted"
    finally:
        measurement.shutdown_all()
    if measurement.baseline is None:
        return 1
    result = measurement.result()
    if arguments.output:
        write_output(arguments.output, result)
    print(header())
    for row in measurement.rows:
        print(format_row(row))
    if result["median_footprint_mb"] is not None:
        print(f"per simulator (median): footprint {result['median_footprint_mb']} MB, Memory Used "
              f"+{result['median_used_growth_mb']} MB; footprint of all at the stop "
              f"{result['total_footprint_at_stop_mb']} MB; "
              f"free at the baseline {measurement.baseline['free_percent']}%")
    print(result["summary"])
    return 0 if measurement.stop != "interrupted" else 130


if __name__ == "__main__":
    sys.exit(main())
