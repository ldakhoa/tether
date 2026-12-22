"""Split the Fleet fixtures by platform without moving the demo or Mac-only tests."""

import os
from functools import lru_cache
from pathlib import Path
import re
import subprocess
import sys

FIXTURES = Path("Scripts/fixtures")
WORKFLOWS = (".github/workflows/fleet-host.yml", ".github/workflows/swift.yml")
# Keep the Darwin process and lock checks here, with the Android wrapper that uses that lock. The
# report tests also use xmllint, which ships with macOS but is absent from minimal Ubuntu images.
MAC_NODE = (
    "Scripts/fixtures/android-wrapper.test.mjs",
    "Scripts/fixtures/heavy.test.mjs",
    "Scripts/fixtures/fleet-priority.test.mjs",
    "Scripts/fixtures/fleet-resources.test.mjs",
    "Scripts/fixtures/live-report.test.mjs",
)
PORTABLE_PYTHON = ("Scripts/fixtures/test_check_fleet_slots.py", "Scripts/fixtures/test_flow_simulator.py")


@lru_cache(maxsize=1)
def portable_node():
    # Match the two globs in make test-flow-fleet, including newly added suites.
    return tuple(sorted(str(path) for pattern in ("*.test.mjs", "*/*.test.mjs")
                        for path in FIXTURES.glob(pattern) if str(path) not in MAC_NODE and path.is_file()))


def portable_only(event, files):
    """Deleted or unknown inputs and manual runs retain the full Mac check."""
    covered = set(portable_node()).union(path for path in PORTABLE_PYTHON if Path(path).is_file())
    return event == "pull_request" and bool(files) and set(files) <= covered


def triggers_host(path):
    """The Fleet CLI has Apple-only integration tests."""
    if path.startswith("Core/crates/tether-fleet/tests/"):
        return True
    if re.fullmatch(r"(Packages/[^/]+/Tests|Core/crates/[^/]+/tests)/.+", path):
        return False
    return path == "Makefile" or path in WORKFLOWS or path.startswith((
        "Core/", "Fleet/", "Packages/", "Tools/panel-preview/", ".github/actions/mac-build/", "Scripts/",
    ))


def host_required(files):
    return not files or any(map(triggers_host, files))


def mac_checks(event, files):
    """Choose Fleet work once on Linux. Unknown diffs and manual runs keep both checks."""
    if event != "pull_request" or not files:
        return "both"
    if not host_required(files) or portable_only(event, files):
        return "none"
    if all(re.fullmatch(r"Core/crates/[^/]+/tests/.+", path) for path in files):
        return "rust"
    if any(path in WORKFLOWS or path.startswith(("Core/", ".github/actions/mac-build/fleet/",
                                                "Scripts/ci/")) for path in files):
        return "both"
    return "demo"


def fixture_test(path):
    if not path.startswith("Scripts/fixtures/"):
        return False
    return path in portable_node() or path in MAC_NODE + PORTABLE_PYTHON + ("Scripts/fixtures/test_report_stuck.py",)


if __name__ == "__main__":
    if sys.argv[1:] == ["linux"]:
        for path in PORTABLE_PYTHON:
            subprocess.run([sys.executable, "-B", path], check=True)
        tests = portable_node()
        if not tests:
            sys.exit("No portable Fleet fixtures found")
    elif sys.argv[1:] == ["mac"]:
        tests = [*MAC_NODE, "Scripts/test-flow-fleet.mjs"]
    else:
        sys.exit("Choose linux or mac")
    os.execvp("node", ["node", "--test", *tests])
