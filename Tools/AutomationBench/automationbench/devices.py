"""The device the benchmark runs on, and the app's own log and process on it.

Only simulators and emulators whose names start with `TetherTest-` are accepted, so a person's own
devices are never touched. Everything here runs outside the timed interval."""

import json
import re
import subprocess
import time

from . import resources

LOG_NAME = "bench.events"


def run(*args, check=True, timeout=120):
    result = subprocess.run([str(a) for a in args], capture_output=True, text=True, timeout=timeout)
    if check and result.returncode:
        raise RuntimeError(f"{' '.join(str(a) for a in args[:4])} failed: {result.stderr.strip()[:300]}")
    return result.stdout


class IOSSimulator:
    platform = "ios"

    def __init__(self, udid):
        self.udid = udid
        self._containers = {}
        devices = json.loads(run("xcrun", "simctl", "list", "devices", "-j"))["devices"]
        found = [d for group in devices.values() for d in group if d["udid"] == udid]
        if not found or not found[0]["name"].startswith("TetherTest-"):
            raise RuntimeError("Choose a simulator whose name starts with TetherTest-")
        if found[0]["state"] != "Booted":
            raise RuntimeError("The simulator is not booted (use Scripts/with-simulator.sh)")
        self.name = found[0]["name"]

    @property
    def ident(self):
        return self.udid

    def simctl(self, *args, check=True):
        return run("xcrun", "simctl", *args, check=check).strip()

    def install(self, path):
        self.simctl("install", self.udid, path)
        self._containers.clear()

    def launch(self, bundle, arguments=(), clean_log=True):
        self.simctl("terminate", self.udid, bundle, check=False)
        self.simctl("launch", self.udid, bundle, *arguments)

    def terminate(self, bundle):
        self.simctl("terminate", self.udid, bundle, check=False)

    def open_url(self, url):
        self.simctl("openurl", self.udid, url)

    def _log_path(self, bundle):
        if bundle not in self._containers:
            container = self.simctl("get_app_container", self.udid, bundle, "data")
            self._containers[bundle] = f"{container}/Documents/{LOG_NAME}"
        return self._containers[bundle]

    def read_log(self, bundle):
        try:
            with open(self._log_path(bundle), encoding="utf-8", errors="replace") as stream:
                return stream.read()
        except FileNotFoundError:
            return ""

    def pid(self, bundle):
        listing = run("xcrun", "simctl", "spawn", self.udid, "launchctl", "list", check=False)
        for line in listing.splitlines():
            fields = line.split("\t")
            if len(fields) == 3 and fields[0].isdigit() and re.search(rf"UIKitApplication:{re.escape(bundle)}\[", fields[2]):
                return int(fields[0])
        return None

    def stats(self, pid):
        return resources.process_stats_macos(pid)


class AndroidEmulator:
    platform = "android"

    def __init__(self, serial, adb="adb"):
        self.serial = serial
        self.adb_path = adb
        name = self.adb("emu", "avd", "name", check=False).splitlines()
        self.name = name[0].strip() if name else ""
        if not self.name.startswith("TetherTest-"):
            raise RuntimeError("Choose an emulator whose AVD name starts with TetherTest-")

    @property
    def ident(self):
        return self.serial

    @property
    def mcp_id(self):
        """Tether names an emulator by its AVD, not by its adb serial."""
        return self.name

    def adb(self, *args, check=True, timeout=120):
        return run(self.adb_path, "-s", self.serial, *args, check=check, timeout=timeout)

    def shell(self, command):
        return self.adb("shell", command, check=False)

    def install(self, path):
        self.adb("install", "-r", "-t", path)

    def launch(self, package, arguments=(), activity=".MainActivity"):
        self.adb("shell", "am", "force-stop", package)
        # Clear the log so every launch starts from an empty record.
        self.adb("shell", f"run-as {package} rm -f files/{LOG_NAME}", check=False)
        self.adb("shell", "am", "start", "-W", "-n", f"{package}/{activity}", *arguments)

    def terminate(self, package):
        self.adb("shell", "am", "force-stop", package, check=False)

    def open_url(self, url):
        self.adb("shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", url)

    def read_log(self, package):
        return self.adb("exec-out", f"run-as {package} cat files/{LOG_NAME}", check=False)

    def pid(self, package):
        out = self.shell(f"pidof -s {package}").strip()
        return int(out) if out.isdigit() else None

    def stats(self, pid):
        return resources.android_proc_stats(self.shell, pid)


class FakeDevice:
    """A device without a device, for tests: a log the test writes and no processes."""

    platform = "fake"
    ident = "fake"
    name = "TetherTest-Fake"

    def __init__(self):
        self.logs = {}
        self.launched = []

    def launch(self, app, arguments=(), **_):
        self.launched.append((app, tuple(arguments)))
        self.logs[app] = ""

    def terminate(self, app):
        pass

    def read_log(self, app):
        return self.logs.get(app, "")

    def pid(self, app):
        return None

    def stats(self, pid):
        return None

    def open_url(self, url):
        self.launched.append(("url", url))
