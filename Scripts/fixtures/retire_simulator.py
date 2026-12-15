"""Retire only a disposable simulator created by test-flow-live.sh."""

import json
import re
import subprocess
import sys
import time
from uuid import UUID


def simctl(*args):
    return subprocess.check_output(
        ["/usr/bin/xcrun", "simctl", *args], timeout=30, stderr=subprocess.PIPE
    )


def retire(name, identifier, run=simctl, sleep=time.sleep):
    if not re.fullmatch(r"TetherTest-(Flow|Services)-[0-9a-fA-F]{8}-[0-9a-fA-F]{3}", name):
        raise ValueError("unexpected test name")
    if str(UUID(identifier)) != identifier.lower():
        raise ValueError("unexpected simulator identifier")

    def matches(required_runtime=None):
        inventory = json.loads(run("list", "devices", "-j"))["devices"]
        if not isinstance(inventory, dict) or not inventory:
            raise ValueError("missing inventory")
        if required_runtime and required_runtime not in inventory:
            raise ValueError("runtime disappeared")
        if not all(isinstance(rows, list) for rows in inventory.values()):
            raise ValueError("malformed inventory")
        return [
            (runtime, row) for runtime, rows in inventory.items() for row in rows
            if row["udid"].lower() == identifier.lower()
        ]

    rows = matches()
    if len(rows) != 1:
        raise ValueError("missing or duplicate simulator")
    runtime, row = rows[0]
    if row["name"] != name or not runtime.startswith("com.apple.CoreSimulator.SimRuntime.iOS-"):
        raise ValueError("cannot verify original simulator")
    run("delete", identifier)
    for attempt in range(6):
        if attempt:
            sleep(1)
        if not matches(runtime):
            return
    raise ValueError("simulator still listed after deletion")


if __name__ == "__main__":
    try:
        retire(*sys.argv[1:])
    except (ValueError, KeyError, TypeError, AttributeError, OSError, subprocess.SubprocessError):
        sys.exit("Simulator cleanup unconfirmed. Inspect the test device set before retrying.")
    print("Verified removal of the test simulator from the CoreSimulator inventory.")
