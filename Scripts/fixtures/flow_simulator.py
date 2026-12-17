"""Boot or retire only a disposable simulator created by test-flow-live.sh."""

import argparse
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


def verified_inventory(name, identifier, run):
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
    return runtime, matches


def boot(name, identifier, run=simctl, launch=subprocess.run):
    verified_inventory(name, identifier, run)
    start = time.monotonic()
    print("Fleet simulator bootstatus started (360 s limit).", file=sys.stderr, flush=True)
    try:
        launch(["/usr/bin/xcrun", "simctl", "bootstatus", identifier, "-b"],
               timeout=360, check=True, stdout=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        print("Fleet simulator bootstatus timed out.", file=sys.stderr)
        raise
    finally:
        elapsed = time.monotonic() - start
        print(f"Fleet simulator bootstatus elapsed {elapsed:.3f} s.", file=sys.stderr, flush=True)


def retire(name, identifier, run=simctl, sleep=time.sleep):
    runtime, matches = verified_inventory(name, identifier, run)
    run("delete", identifier)
    for attempt in range(6):
        if attempt:
            sleep(1)
        if not matches(runtime):
            return
    raise ValueError("simulator still listed after deletion")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("operation", choices=["boot", "retire"])
    parser.add_argument("name")
    parser.add_argument("identifier")
    args = parser.parse_args()
    try:
        if args.operation == "boot":
            boot(args.name, args.identifier)
            sys.exit(0)
        retire(args.name, args.identifier)
    except (ValueError, KeyError, TypeError, AttributeError, OSError, subprocess.SubprocessError):
        if args.operation == "boot":
            sys.exit("Simulator identity or boot readiness unconfirmed. Skipping test execution.")
        sys.exit("Simulator cleanup unconfirmed. Inspect the test device set before retrying.")
    print("Verified removal of the test simulator from the CoreSimulator inventory.")
