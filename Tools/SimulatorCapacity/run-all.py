"""Run several capacity measurements unattended, each when the Mac is quiet. Python 3.9+.

    python3 -I Tools/SimulatorCapacity/run-all.py --results <folder> --boot-command <tether-sim> \\
        --run "com.apple.CoreSimulator.SimRuntime.iOS-27-0,iPhone 17,full,24" [--run ...] [--detach]

Each --run is "runtime,device type,mode,cap". For every run, in order, it:

1. waits, holding no lock, until the Mac has been quiet for --quiet-minutes without a break:
   memory pressure normal, swap not growing, Memory Used at most --max-used-gb, no build holding
   the heavy.sh lock and at least --min-disk-gb free;
2. makes the run's devices (a prepared device and clones, with devices.py), measures with
   capacity.py inside its own `with-simulator.sh --no-boot` session wrapped in heavy.sh, and
   deletes the devices;
3. waits for memory pressure to return to normal.

Everything goes to the results folder as it happens: progress.log, one JSON and one log per run,
and runs.csv with one line per finished run. A run during which the Mac slept is recorded,
discarded and repeated (at most --sleep-retries times). The whole thing gives up after
--max-wait-hours of waiting for quiet, and writes the quietest moment it saw to
best-baseline.json.

On an error or a signal it stops the measurement under way (which shuts its devices down), then
deletes every device it created, and only those. --detach starts it in the background under
`caffeinate -i`, so the Mac does not idle-sleep while it waits and measures, and prints its process
id.
"""

import argparse
import csv
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import traceback

HERE = Path(__file__).resolve().parent
SCRIPTS = HERE.parent.parent / "Scripts"
PREFIX = "TetherTest-"
sys.dont_write_bytecode = True  # no __pycache__ in the checkout
sys.path.insert(0, str(HERE))
import capacity  # noqa: E402  (the same readings capacity.py records)


class Stop(Exception):
    pass


def stamp():
    return time.strftime("%Y-%m-%d %H:%M:%S")


class Runner:
    def __init__(self, arguments):
        self.arguments = arguments
        self.results = Path(arguments.results)
        self.results.mkdir(parents=True, exist_ok=True)
        self.progress = self.results / "progress.log"
        self.started_at = time.monotonic()
        self.waited = 0.0  # seconds spent waiting for quiet, across all runs
        self.best = None  # the quietest moment seen while waiting
        self.child = None  # the measurement or device step under way
        self.list_files = []  # device lists of runs not yet cleaned up
        self.before = {}  # simulators that existed before each run's devices were made, by tag

    def log(self, text):
        line = f"{stamp()}  {text}"
        print(line, flush=True)
        with self.progress.open("a") as file:
            file.write(line + "\n")

    # Waiting for quiet

    def heavy_lock_free(self):
        path = os.environ.get("TETHER_HEAVY_LOCK") or "/tmp/tether-heavy.lock"
        try:
            handle = os.open(path, os.O_RDONLY)
        except FileNotFoundError:
            return True
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            fcntl.flock(handle, fcntl.LOCK_UN)
            return True
        except BlockingIOError:
            return False
        finally:
            os.close(handle)

    def reading(self):
        used, _ = capacity.memory_used()
        return {
            "time": stamp(),
            "pressure": capacity.pressure_level(),
            "used_mb": round(used),
            "swap_used_mb": round(capacity.swap_used_mb()),
            "disk_free_gb": round(capacity.disk_free_gb(), 1),
            "build_running": not self.heavy_lock_free(),
        }

    def loud(self, now, quiet_start):
        """Why the Mac is not quiet now, or None."""
        a = self.arguments
        if now["pressure"] != capacity.NORMAL:
            return f"pressure {capacity.LEVEL_NAMES.get(now['pressure'], now['pressure'])}"
        if now["used_mb"] > a.max_used_gb * 1024:
            return f"Memory Used {now['used_mb'] / 1024:.1f} GB"
        if now["build_running"] and not a.allow_builds:
            return "a build holds heavy.sh"
        if now["disk_free_gb"] < a.min_disk_gb:
            return f"free disk {now['disk_free_gb']} GB"
        if quiet_start and now["swap_used_mb"] - quiet_start["swap_used_mb"] > a.swap_tolerance_mb:
            return f"swap grew by {now['swap_used_mb'] - quiet_start['swap_used_mb']} MB"
        return None

    def wait_for_quiet(self, label):
        a = self.arguments
        self.log(f"{label}: waiting for {a.quiet_minutes} quiet minutes")
        quiet_start, last_reason, last_report = None, None, 0.0
        while True:
            now = self.reading()
            if self.best is None or (now["pressure"], now["used_mb"]) < (self.best["pressure"], self.best["used_mb"]):
                self.best = now
            reason = self.loud(now, quiet_start)
            if reason:
                quiet_start = None
                # Say so when the reason changes kind, and every half hour while it stays.
                kind = reason.split()[0]
                if kind != last_reason or time.monotonic() - last_report > 1800:
                    self.log(f"{label}: not quiet ({reason})")
                    last_report = time.monotonic()
                last_reason = kind
            else:
                if quiet_start is None:
                    quiet_start = dict(now, monotonic=time.monotonic())
                    self.log(f"{label}: quiet since now (used {now['used_mb']} MB, swap {now['swap_used_mb']} MB)")
                    last_reason = None
                elif time.monotonic() - quiet_start["monotonic"] >= a.quiet_minutes * 60:
                    self.log(f"{label}: quiet for {a.quiet_minutes} minutes")
                    return now
            if self.waited >= a.max_wait_hours * 3600:
                (self.results / "best-baseline.json").write_text(json.dumps(self.best, indent=2) + "\n")
                raise Stop(f"the Mac was not quiet within {a.max_wait_hours} h of waiting; "
                           f"the quietest moment is in best-baseline.json")
            time.sleep(a.poll)
            self.waited += a.poll

    def wait_for_normal(self, label, limit=1800):
        deadline = time.monotonic() + limit
        while capacity.pressure_level() != capacity.NORMAL and time.monotonic() < deadline:
            time.sleep(5)
        self.log(f"{label}: pressure {capacity.LEVEL_NAMES.get(capacity.pressure_level())}")

    # Running

    def call(self, command, log_path):
        """Runs a step in its own process group, so a signal can stop all of it."""
        with open(log_path, "a") as log:
            self.child = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            status = self.child.wait()
        self.child = None
        return status

    def stop_child(self):
        if self.child is None or self.child.poll() is not None:
            return
        self.log("stopping the step under way")
        # capacity.py shuts its devices down on SIGTERM; with-simulator.sh does too.
        os.killpg(self.child.pid, signal.SIGTERM)
        try:
            self.child.wait(timeout=300)
        except subprocess.TimeoutExpired:
            os.killpg(self.child.pid, signal.SIGKILL)
            self.child.wait()

    def made_devices(self, tag, list_file):
        """The run's devices: those in its list, plus any with its name made since it started
        (devices.py could have been stopped between creating one and writing it down)."""
        udids = []
        if list_file.exists():
            udids = [line.strip() for line in list_file.read_text().splitlines() if line.strip()]
        before = self.before.get(tag, set())
        ours = re.compile(re.escape(f"{PREFIX}Capacity-{tag}-") + r"\d+")
        for udid, (name, _) in capacity.simulators().items():
            if udid not in before and udid not in udids and ours.fullmatch(name):
                udids.append(udid)
        return udids

    def delete_devices(self, tag):
        list_file = self.results / f"{tag}-udids.txt"
        udids = self.made_devices(tag, list_file)
        if udids:
            list_file.write_text("".join(f"{udid}\n" for udid in udids))
            status = self.call(["/usr/bin/python3", "-I", str(HERE / "devices.py"), "delete", str(list_file)],
                               self.results / f"{tag}.log")
            if status != 0:
                self.log(f"{tag}: deleting the devices failed ({status}); their identifiers are in {list_file.name}")
                return
            self.log(f"{tag}: deleted {len(udids)} devices")
        if list_file in self.list_files:
            self.list_files.remove(list_file)
        self.before.pop(tag, None)

    def slept_between(self, wall_start, wall_end, mono_start, mono_end):
        """Whether the Mac slept: the monotonic clock stops during sleep, the wall clock does not.
        Returns the evidence, or None."""
        gap = (wall_end - wall_start) - (mono_end - mono_start)
        events = []
        try:
            log = subprocess.run(["/usr/bin/pmset", "-g", "log"], capture_output=True, text=True, timeout=120).stdout
            first, last = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(wall_start)), \
                time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(wall_end))
            for line in log.splitlines():
                match = re.match(r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) [+-]\d{4} (Sleep|Wake|DarkWake)\s", line)
                if match and first <= match.group(1) <= last:
                    events.append(line.strip()[:120])
        except subprocess.SubprocessError:
            pass
        if gap > 30 or events:
            return f"clock gap {gap:.0f} s; pmset: {events[:4] or 'no entries'}"
        return None

    def measure(self, number, run):
        runtime, model, mode, cap = run
        tag = f"{number}-{runtime.rsplit('.', 1)[-1]}-{mode}"
        for attempt in range(1, self.arguments.sleep_retries + 2):
            name = tag if attempt == 1 else f"{tag}-repeat{attempt - 1}"
            self.wait_for_quiet(name)
            list_file = self.results / f"{name}-udids.txt"
            log_path = self.results / f"{name}.log"
            self.before[name] = set(capacity.simulators())
            self.list_files.append(list_file)
            wall_start, mono_start = time.time(), time.monotonic()
            self.log(f"{name}: making {cap + 1} {model} devices on {runtime}")
            create = ["/usr/bin/python3", "-I", str(HERE / "devices.py"), "create"]
            if self.arguments.dry_run:
                create.append("--no-first-boot")
            status = self.call([*create, f"Capacity-{name}", model, runtime, str(cap + 1), str(list_file)], log_path)
            if status != 0:
                self.delete_devices(name)
                raise Stop(f"{name}: making the devices failed ({status}); see {log_path.name}")
            udids = ",".join(line.strip() for line in list_file.read_text().splitlines() if line.strip())
            self.log(f"{name}: measuring, {mode}, cap {cap}")
            output = self.results / f"{name}.json"
            command = [
                str(SCRIPTS / "with-simulator.sh"), "--no-boot", udids,
                str(SCRIPTS / "heavy.sh"), "/usr/bin/python3", "-I", str(HERE / "capacity.py"),
                "--mode", mode, "--cap", str(cap), "--settle", str(self.arguments.settle),
                "--output", str(output), *self.arguments.boot_command,
            ]
            status = self.call(command, log_path)
            wall_end, mono_end = time.time(), time.monotonic()
            self.delete_devices(name)
            if status != 0 and not output.exists() and "Memory pressure stayed at level" in log_path.read_text():
                # The Mac got busy again between the quiet wait and the baseline: wait again.
                self.log(f"{name}: no baseline, the Mac got busy again; trying again")
                continue
            if "Results would be mislabelled" in log_path.read_text():
                # A device came up in the other mode: the boot command is wrong for this run, and
                # repeating it would only repeat that.
                raise Stop(f"{name}: INVALID, a device did not boot {mode}; see {log_path.name}")
            if status != 0 or not output.exists():
                raise Stop(f"{name}: the measurement failed ({status}); see {log_path.name}")
            result = json.loads(output.read_text())
            slept = self.slept_between(wall_start, wall_end, mono_start, mono_end)
            if slept:
                discarded = output.with_name(f"{name}.discarded-sleep.json")
                output.rename(discarded)
                self.log(f"{name}: DISCARDED, the Mac slept during the run ({slept}); {discarded.name}")
                self.wait_for_normal(name)
                continue
            self.log(f"{name}: {result['summary']}")
            self.record(name, runtime, model, result)
            self.wait_for_normal(name)
            return
        raise Stop(f"{tag}: no attempt finished awake with a baseline")

    def record(self, name, runtime, model, result):
        path = self.results / "runs.csv"
        fields = ["run", "runtime", "model", "mode", "fit", "stopped_by", "median_used_growth_mb",
                  "median_footprint_mb", "total_footprint_at_stop_mb", "baseline_free_percent",
                  "baseline_used_mb", "passing_warnings", "finished"]
        new = not path.exists()
        with path.open("a", newline="") as file:
            writer = csv.DictWriter(file, fieldnames=fields)
            if new:
                writer.writeheader()
            writer.writerow({
                "run": name, "runtime": runtime, "model": model, "mode": result["mode"], "fit": result["fit"],
                "stopped_by": result["stopped_by"], "median_used_growth_mb": result["median_used_growth_mb"],
                "median_footprint_mb": result["median_footprint_mb"],
                "total_footprint_at_stop_mb": result["total_footprint_at_stop_mb"],
                "baseline_free_percent": result["baseline"]["free_percent"],
                "baseline_used_mb": result["baseline"]["used_mb"],
                "passing_warnings": result["passing_warnings"], "finished": stamp(),
            })

    def cleanup(self):
        self.stop_child()
        for list_file in list(self.list_files):
            self.delete_devices(list_file.name[: -len("-udids.txt")])


def parse_run(text):
    parts = [part.strip() for part in text.split(",")]
    if len(parts) != 4 or parts[2] not in ("full", "slim"):
        raise argparse.ArgumentTypeError(f"expected \"runtime,device type,full|slim,cap\", got {text!r}")
    return parts[0], parts[1], parts[2], int(parts[3])


def parse():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--results", required=True, help="folder for progress.log, the runs' files and runs.csv")
    parser.add_argument("--boot-command", required=True, nargs="+", help="such as path/to/tether-sim")
    parser.add_argument("--run", type=parse_run, action="append", required=True, help="runtime,device type,mode,cap")
    parser.add_argument("--settle", type=int, default=60)
    parser.add_argument("--quiet-minutes", type=float, default=10)
    parser.add_argument("--max-used-gb", type=float, default=12)
    parser.add_argument("--min-disk-gb", type=float, default=20)
    parser.add_argument("--swap-tolerance-mb", type=int, default=64, help="swap growth still counted as not growing")
    parser.add_argument("--max-wait-hours", type=float, default=12)
    parser.add_argument("--poll", type=int, default=30, help="seconds between quiet checks")
    parser.add_argument("--sleep-retries", type=int, default=2,
                        help="repeats of a run the Mac slept through, or that found no quiet baseline")
    parser.add_argument("--dry-run", action="store_true", help="make the devices without their first boot")
    parser.add_argument("--allow-builds", action="store_true", help="count a running build as quiet (for dry runs)")
    parser.add_argument("--detach", action="store_true", help="run in the background under caffeinate -i")
    return parser.parse_args()


def main():
    arguments = parse()
    if os.environ.get("TETHER_SIM_HELD") == "1" or os.environ.get("TETHER_HEAVY_HELD") == "1":
        raise SystemExit("Start this outside any simulator session or heavy.sh: it takes them itself, run by run.")
    if arguments.detach:
        results = Path(arguments.results)
        results.mkdir(parents=True, exist_ok=True)
        command = ["/usr/bin/caffeinate", "-i", "/usr/bin/python3", "-I", *sys.argv]
        command.remove("--detach")
        with open(results / "runner.out", "a") as out:
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT,
                                       start_new_session=True)
        (results / "runner.pid").write_text(f"{process.pid}\n")
        print(f"started under caffeinate -i, process {process.pid}; progress in {results / 'progress.log'}")
        return 0

    runner = Runner(arguments)
    # The process to signal to stop the runner (with --detach, caffeinate's child).
    (runner.results / "runner-python.pid").write_text(f"{os.getpid()}\n")

    def interrupted(received, _):
        raise Stop(f"stopped by {signal.Signals(received).name}")

    for received in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(received, interrupted)
    runner.log(f"starting {len(arguments.run)} runs with {' '.join(arguments.boot_command)}")
    status = 0
    try:
        for number, run in enumerate(arguments.run, start=1):
            runner.measure(number, run)
        runner.log("all runs finished")
    except Stop as reason:
        runner.log(f"STOPPED: {reason}")
        status = 1
    except Exception as error:  # an unexpected failure still cleans up
        runner.log(f"FAILED: {error!r}\n{traceback.format_exc()}")
        status = 1
    finally:
        for received in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(received, signal.SIG_IGN)
        runner.cleanup()
        runner.log("cleaned up")
    return status


if __name__ == "__main__":
    sys.exit(main())
