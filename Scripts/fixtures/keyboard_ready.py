"""Check that the new iPhone can serve the keyboard fixture before running swift test."""

import os
from pathlib import Path
import runpy
import subprocess
import sys
import time

helpers = runpy.run_path(str(Path(__file__).with_name("flow_simulator.py")))
name, udid, *command = sys.argv[1:]
if (os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
        or os.environ.get("TETHER_ISOLATED_TEST_DEVICES") != "1"
        or os.environ.get("TETHER_SIM_HELD") != "1"
        or os.environ.get("TETHER_SIM_UDID") != udid or os.environ.get("TETHER_SIM_UDIDS") != udid
        or command[:2] != ["swift", "test"]):
    sys.exit("No isolated keyboard test iPhone under the simulator lock.")
# A new installation is still starting system apps when bootstatus returns.
# Measure the same local round trip the keyboard checks depend on.
since = time.monotonic()
def inventory(*args):
    while True:
        try:
            return helpers["simctl"](*args)
        except subprocess.TimeoutExpired:
            if time.monotonic() - since >= 300:
                raise
            print("Waiting for the device list on the fresh runner.", flush=True)

runtime, matches = helpers["verified_inventory"](name, udid, inventory)
rows = matches(runtime)
if len(rows) != 1 or rows[0][1]["name"] != name or rows[0][1]["state"] != "Booted":
    sys.exit("The keyboard test iPhone is not booted.")

successive = 0
while time.monotonic() - since < 420:
    start = time.monotonic()
    try:
        ok = subprocess.run(
            ["/usr/bin/xcrun", "simctl", "spawn", udid, "launchctl", "list"],
            timeout=15, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        ).returncode == 0
    except subprocess.TimeoutExpired:
        ok = False
    elapsed = time.monotonic() - start
    successive = successive + 1 if ok and elapsed < 1.0 else 0
    print(f"Guest response {elapsed:.3f}s after {time.monotonic()-since:.1f}s ({successive}/3) host load {os.getloadavg()[0]:.2f}", flush=True)
    if successive == 3:
        os.execvp(command[0], command)
    time.sleep(4)
sys.exit("The new iPhone did not become responsive within 7 min.")
