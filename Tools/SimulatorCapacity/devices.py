r"""Make and remove the test simulators for a capacity run. Python 3.9+.

    python3 -I Tools/SimulatorCapacity/devices.py create [--no-first-boot] <name> <device type> \
        <runtime> <count> <list file>
    python3 -I Tools/SimulatorCapacity/devices.py delete <list file>

`create` makes one simulator named `TetherTest-<name>-1`, boots it once inside
Scripts/with-simulator.sh so its first-boot setup is done, shuts it down, then clones it into
`TetherTest-<name>-2` and so on (clones share unchanged data on APFS). The identifiers go to the
list file, one per line, and are printed comma-separated for TETHER_SIM_UDIDS.

`--no-first-boot` skips the first boot, for trying the tools out without booting anything.

`delete` deletes exactly the simulators in the list file, refusing any whose name does not start
with `TetherTest-`, then removes the file.
"""

import json
from pathlib import Path
import subprocess
import sys

PREFIX = "TetherTest-"
HERE = Path(__file__).resolve().parent
SCRIPTS = HERE.parent.parent / "Scripts"


def simctl(*arguments):
    command = ["/usr/bin/xcrun", "simctl", *arguments]
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()


def names():
    listing = json.loads(simctl("list", "devices", "-j"))
    return {device["udid"]: device["name"] for devices in listing["devices"].values() for device in devices}


def create(name, device_type, runtime, count, list_file, first_boot=True):
    list_file = Path(list_file)
    if list_file.exists():
        sys.exit(f"{list_file} already exists; delete that run's devices first.")
    made = []
    try:
        first = simctl("create", f"{PREFIX}{name}-1", device_type, runtime)
        made.append(first)
        list_file.write_text(first + "\n")
        # The first boot does one-off setup that clones then inherit.
        if first_boot:
            subprocess.run([str(SCRIPTS / "with-simulator.sh"), first, "/usr/bin/true"], check=True)
        for number in range(2, count + 1):
            made.append(simctl("clone", first, f"{PREFIX}{name}-{number}"))
            list_file.write_text("".join(f"{udid}\n" for udid in made))
    finally:
        if made:
            list_file.write_text("".join(f"{udid}\n" for udid in made))
    print(",".join(made))


def delete(list_file):
    list_file = Path(list_file)
    udids = [line.strip() for line in list_file.read_text().splitlines() if line.strip()]
    known = names()
    for udid in udids:
        name = known.get(udid)
        if name is None:
            print(f"{udid} no longer exists", file=sys.stderr)
            continue
        if not name.startswith(PREFIX):
            sys.exit(f"{udid} is \"{name}\", not a {PREFIX} device; refusing to delete it.")
    for udid in udids:
        if udid in known:
            subprocess.run(["/usr/bin/xcrun", "simctl", "shutdown", udid], capture_output=True)
            simctl("delete", udid)
            print(f"deleted {known[udid]} ({udid})")
    list_file.unlink()


def main():
    arguments = sys.argv[1:]
    first_boot = "--no-first-boot" not in arguments
    arguments = [argument for argument in arguments if argument != "--no-first-boot"]
    if len(arguments) == 6 and arguments[0] == "create":
        create(arguments[1], arguments[2], arguments[3], int(arguments[4]), arguments[5], first_boot)
    elif len(arguments) == 2 and arguments[0] == "delete":
        delete(arguments[1])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
