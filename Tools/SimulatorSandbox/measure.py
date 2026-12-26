#!/usr/bin/env python3
"""Checks what an app in an iOS simulator can reach on its Mac, with and without a sandbox.

    Scripts/with-simulator.sh --shared --no-boot <udid>,<other udid> \\
        Tools/SimulatorSandbox/measure.py probe <build folder> <work folder> [--sandbox]
    Scripts/with-simulator.sh --no-boot <udid> \\
        Tools/SimulatorSandbox/measure.py time <build folder> <work folder> [--runs 10]

The build folder is what build.sh made. With --sandbox the simulator boots the way a Fleet worker
boots it, through tether-sim (`swift build` in Packages/TetherSimulator) and the library of
Scripts/build-sim-sandbox.sh. The work folder is empty and private to this script; the
files, ports and processes the app tries to reach are made in it or by it. The other simulator is
only a data folder with one file of ours in it and is never booted.
"""
import argparse
import ctypes
import json
import math
import os
import pathlib
import pty
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from multiprocessing import shared_memory

PACKAGE = pathlib.Path(__file__).resolve().parents[2] / "Packages/TetherSimulator"
TETHER_SIM = os.environ.get("TETHER_SIM", str(PACKAGE / ".build/debug/tether-sim"))
APP = "dev.tether.sandboxprobe"
# Services of the Mac an app has no business with. They are only looked up, never called.
SERVICES = [
    "com.apple.pasteboard.1",
    "com.apple.windowserver.active",
    "com.apple.coreservices.launchservicesd",
    "com.apple.SecurityServer",
    "com.apple.tccd",
    "com.apple.CoreSimulator.CoreSimulatorService",
]


def simctl(*words, check=True, env=None, timeout=300):
    return subprocess.run(
        ["/usr/bin/xcrun", "simctl", *words],
        check=check, capture_output=True, text=True, timeout=timeout, env={**os.environ, **(env or {})},
    ).stdout.strip()


def device(udid):
    for runtime, devices in json.loads(simctl("list", "devices", "-j"))["devices"].items():
        for one in devices:
            if one["udid"] == udid:
                return one, runtime
    raise SystemExit("no such simulator")


def tether_sim(*words, ports=None, timeout=300):
    """Runs tether-sim, for a simulator in the sandbox when `ports` is a list."""
    option = [] if ports is None else ["--sandbox=" + ",".join(map(str, ports)) if ports else "--sandbox"]
    env = {"TETHER_SIM_SANDBOX_LIBRARY": str(PACKAGE / "SimSandbox/build/TetherSimSandbox.dylib"), **os.environ}
    subprocess.run([TETHER_SIM, *option, *words], check=True, capture_output=True, text=True, timeout=timeout, env=env)


def check_memory():
    level = subprocess.run(["/usr/sbin/sysctl", "-n", "kern.memorystatus_vm_pressure_level"], capture_output=True, text=True).stdout
    if int(level) != 1:
        raise SystemExit("the Mac is short of memory; stopped before a boot")


def boot(udid, ports):
    """Boots the simulator, in the sandbox when `ports` is a list, and returns the seconds it took."""
    check_memory()
    started = time.monotonic()
    tether_sim("boot", udid, ports=ports)
    seconds = time.monotonic() - started
    if ports is not None:
        # Tether checks the same before it uses the device; this asks independently of its code.
        found = processes(udid)[1]
        outside = sum(value != 1 for value in sandboxed(found).values())
        if outside or not found:
            raise OSError(f"{outside} of {len(found)} processes of the simulator are not in the sandbox")
    return seconds


def processes(udid):
    """The device's launchd_sim and everything below it, as {pid: (parent, resident KiB, name)}."""
    table = {}
    listing = subprocess.run(["/bin/ps", "-axo", "pid=,ppid=,rss=,args="], capture_output=True, text=True).stdout
    for line in listing.splitlines():
        pid, parent, resident, words = line.split(None, 3)
        table[int(pid)] = (int(parent), int(resident), words)
    roots = [pid for pid, row in table.items() if row[2].startswith("launchd_sim ") or "/launchd_sim " in row[2]]
    roots = [pid for pid in roots if f"/{udid}/" in table[pid][2]]
    found, queue = {}, list(roots)
    while queue:
        pid = queue.pop()
        found[pid] = table[pid]
        queue += [child for child, row in table.items() if row[0] == pid and child not in found]
    return roots, found


def sandboxed(pids):
    library = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    return {pid: library.sandbox_check(pid, None, 0) for pid in pids}


def footprint(pids):
    """MiB the processes take by themselves, as Activity Monitor counts it (ri_phys_footprint)."""
    library, total = ctypes.CDLL("/usr/lib/libSystem.B.dylib"), 0
    for pid in pids:
        usage = (ctypes.c_uint64 * 64)()
        if library.proc_pid_rusage(pid, 4, usage) == 0:
            total += usage[9]
    return total / (1 << 20)


class Bait:
    """What the app tries to reach: all of it made here and removed at the end."""

    def __init__(self, work, other):
        # Its own folder outside every folder the profile names.
        self.folder = pathlib.Path(tempfile.mkdtemp(prefix="bait.", dir=work))
        self.file = self.folder / "file"
        self.file.write_text("made for the probe\n")
        self.other = pathlib.Path(device(other)[0]["dataPath"]) / "sandbox-probe"
        self.other.parent.mkdir(parents=True, exist_ok=True)
        self.other.write_text("made for the probe\n")
        self.sockets = []
        self.port4 = self.listen(socket.AF_INET, ("127.0.0.1", 0))
        self.port6 = self.listen(socket.AF_INET6, ("::1", 0))
        self.reverse = self.listen(socket.AF_INET, ("127.0.0.1", 0))
        # Short: a socket's path has a length limit.
        self.path = self.folder / "s"
        self.listen(socket.AF_UNIX, str(self.path))
        self.marker = "sandbox-probe-" + os.urandom(8).hex()
        self.process = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(600)"], env={"PROBE": self.marker})
        self.terminal = pty.openpty()
        self.memory = shared_memory.SharedMemory(create=True, size=4096)

    def listen(self, family, address):
        one = socket.socket(family, socket.SOCK_STREAM)
        one.bind(address)
        one.listen(8)
        self.sockets.append(one)
        return one.getsockname()[1] if family != socket.AF_UNIX else None

    def config(self):
        def free():
            with socket.socket() as one:
                one.bind(("127.0.0.1", 0))
                return one.getsockname()[1]
        route = subprocess.run(["/sbin/route", "-n", "get", "default"], capture_output=True, text=True).stdout
        fields = dict(line.strip().split(": ", 1) for line in route.splitlines() if ": " in line)
        lan = subprocess.run(["/usr/sbin/ipconfig", "getifaddr", fields.get("interface", "en0")], capture_output=True, text=True).stdout.strip()
        config = {
            "folder": str(self.folder), "file": str(self.file), "other": str(self.other),
            "home": os.path.expanduser("~"), "devices": str(self.other.parents[2]),
            "port4": self.port4, "port6": self.port6, "reverse": self.reverse, "closed": free(), "listen": free(),
            "socket": str(self.path), "pid": self.process.pid, "marker": self.marker,
            "terminal": os.ttyname(self.terminal[1]), "memory": "/" + self.memory.name.lstrip("/"),
            "services": SERVICES,
        }
        if lan:
            config["lan"] = lan
        if fields.get("gateway", "").count(".") == 3:
            config["gateway"] = fields["gateway"]
        return config

    def remove(self):
        self.process.kill()
        self.process.wait()
        for one in self.sockets:
            one.close()
        for one in self.terminal:
            os.close(one)
        self.memory.close()
        self.memory.unlink()
        for one in (self.other, pathlib.Path(str(self.other) + ".written"), *self.folder.iterdir(), self.folder):
            if one.is_dir():
                one.rmdir()
            else:
                one.unlink(missing_ok=True)


def launch(udid, env):
    """Starts the app. The home screen of a sandboxed simulator can miss an app that was just
    installed; like Tether, this restarts it and tries again."""
    for attempt in range(6):
        try:
            return simctl("launch", udid, APP, env=env)
        except subprocess.CalledProcessError as error:
            if attempt == 5 or "unknown to FrontBoard" not in error.stderr:
                raise
            if attempt == 0:
                simctl("spawn", udid, "launchctl", "kickstart", "-k", "system/com.apple.SpringBoard")
            time.sleep(3)


def check_app(udid, build, work, bait, ports):
    """Installs and starts the app, and returns what it wrote down."""
    report = {}
    started = time.monotonic()
    tether_sim("install", udid, str(pathlib.Path(build).resolve() / "SandboxProbe.app"), ports=ports)
    report["install s"] = round(time.monotonic() - started, 2)
    config = bait.config()
    # Installing again keeps what an earlier run wrote.
    documents = pathlib.Path(simctl("get_app_container", udid, APP, "data")) / "Documents"
    shutil.rmtree(documents, ignore_errors=True)
    documents.mkdir()
    launch(udid, {"SIMCTL_CHILD_SANDBOX_PROBE": json.dumps(config)})
    result = documents / "result.json"
    for _ in range(200):
        if result.exists():
            break
        time.sleep(0.1)
    report["app"] = json.loads(result.read_text()) if result.exists() else "the app wrote nothing"
    if result.exists() and report["app"].pop("run", {}).get("detail") != config["marker"]:
        raise SystemExit("the result is from another run")
    # From the Mac's side: what really happened.
    try:
        socket.create_connection(("127.0.0.1", config["listen"]), timeout=2).close()
        report["Mac reaches the app's port"] = True
    except OSError:
        report["Mac reaches the app's port"] = False
    report["file written"] = (bait.folder / "written").exists()
    report["program ran"] = (bait.folder / "touched").exists()
    report["other simulator written"] = pathlib.Path(str(bait.other) + ".written").exists()
    report["process ended"] = bait.process.poll() is not None
    picture = pathlib.Path(work) / f"{udid}.png"
    simctl("io", udid, "screenshot", str(picture))
    report["screenshot bytes"] = picture.stat().st_size
    return report


def probe(options):
    udid, other = os.environ["TETHER_SIM_UDIDS"].split(",")
    work = pathlib.Path(options.work)
    bait = Bait(work, other)
    report = {}
    try:
        ports = [bait.reverse] if options.sandbox else None
        report["boot s"] = round(boot(udid, ports), 1)
        report |= check_app(udid, options.build, work, bait, ports)
        if options.command_line:
            env = {**os.environ, "PROBE_UDID": udid, "PROBE_WORK": str(work)}
            report["command"] = subprocess.run(options.command_line, env=env, timeout=240).returncode
        # After everything above, so that programs it started in the device are counted too.
        roots, found = processes(udid)
        state = sandboxed(found)
        report["processes"] = len(found)
        report["processes in a sandbox"] = sum(1 for value in state.values() if value == 1)
        report["not in a sandbox"] = sorted({os.path.basename(found[pid][2].split(" ")[0]) for pid, value in state.items() if value != 1})[:20]
    except (subprocess.SubprocessError, OSError) as error:
        report["failed"] = f"{error} {getattr(error, 'stderr', '')}"
    finally:
        simctl("shutdown", udid, check=False)
        bait.remove()
    text = json.dumps(report, indent=2, sort_keys=False)
    name = "sandbox" if options.sandbox else "plain"
    (work / f"{udid}.{name}.json").write_text(text)
    for key, value in report.pop("app", {}).items() if isinstance(report.get("app"), dict) else []:
        print("REACHED" if value["reached"] else "refused", key, "|", value["detail"])
    print(json.dumps(report, indent=1))
    if "failed" in report or report.get("command") or report["not in a sandbox"] and options.sandbox:
        raise SystemExit(1)


def measure_time(options):
    udid = os.environ["TETHER_SIM_UDIDS"].split(",")[0]
    rows = {"plain": [], "sandbox": []}
    try:
        # Taking turns, so that a slow spell of the Mac touches both. The first pair is not counted.
        for turn in range(options.runs + 1):
            for name in rows:
                seconds = boot(udid, [] if name == "sandbox" else None)
                time.sleep(5)
                _, found = processes(udid)
                memory = footprint(found)
                simctl("shutdown", udid)
                if turn:
                    rows[name].append((seconds, memory, len(found)))
                print(name, turn, round(seconds, 2), round(memory), len(found), flush=True)
    finally:
        simctl("shutdown", udid, check=False)
        for name, values in rows.items():
            for column, unit in ((0, "s to boot"), (1, "MiB"), (2, "processes")):
                ordered = sorted(value[column] for value in values)
                if ordered:
                    p90 = ordered[max(0, math.ceil(0.9 * len(ordered)) - 1)]
                    print(f"{name}: {unit}: p50 {statistics.median(ordered):.2f}, p90 {p90:.2f}, n={len(ordered)}")


parser = argparse.ArgumentParser()
parser.add_argument("what", choices=["probe", "time"])
parser.add_argument("build")
parser.add_argument("work")
parser.add_argument("--sandbox", action="store_true")
parser.add_argument("--runs", type=int, default=10)
parser.add_argument("--then", dest="command_line", nargs=argparse.REMAINDER, help="a command to run while the device is up")
options = parser.parse_args()
probe(options) if options.what == "probe" else measure_time(options)
