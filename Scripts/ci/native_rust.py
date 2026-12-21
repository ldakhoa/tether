"""Run native Rust checks alongside the full Linux workspace check."""

import json
import os
from pathlib import Path
import subprocess
import sys

from swift_checks import changed_files


# These suites have the same cases on Linux and macOS. New crates and every
# crate with Apple-specific code stay on the Mac, even when unchanged.
PORTABLE = {"tether-h264-wasm", "tether-hub", "tether-net", "tether-remote", "tether-remote-wasm"}


def workspace():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--manifest-path", "Core/Cargo.toml", "--locked",
         "--offline", "--format-version", "1", "--no-deps"], timeout=30,
    ))
    graph = {}
    for package in metadata["packages"]:
        name = package["name"]
        expected = Path("Core/crates", name, "Cargo.toml")
        if Path(package["manifest_path"]).resolve() != expected.resolve():
            raise ValueError("Unexpected crate path")
        graph[name] = {dep["name"] for dep in package["dependencies"] if dep.get("path")}
    return graph


def exclusions(files, graph):
    """Only omit unchanged portable crates whose local dependencies are unchanged too."""
    changed = set()
    for path in files:
        parts = path.split("/")
        if (len(parts) < 5 or parts[:2] != ["Core", "crates"] or parts[2] not in graph
                or parts[3] not in ("src", "tests")):
            return []
        changed.add(parts[2])
    if not changed or any(deps - graph.keys() for deps in graph.values()):
        return []
    while True:
        more = {name for name, deps in graph.items() if deps & changed} - changed
        if not more:
            return sorted((PORTABLE & graph.keys()) - changed)
        changed.update(more)


def native_checks():
    skip = []
    if os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
        try:
            skip = exclusions(changed_files(), workspace())
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError):
            print("::warning::Cannot determine affected Rust crates. Running the full Mac check.")
    if not skip:
        return subprocess.call(["Scripts/check.sh"])

    # Linux runs the complete check, including formatting, privacy and middleware.
    # Keep Clippy on every native target. A lint failure must not hide test failures.
    print("Unchanged suites covered by Linux:", ", ".join(skip), flush=True)
    flags = ["--locked", "-j", os.environ.get("JOBS", "4"), "--workspace"]
    lint = subprocess.call(["../Scripts/heavy.sh", "cargo", "clippy", *flags, "--all-targets",
                            "--", "-D", "warnings"], cwd="Core")
    filters = [arg for name in skip for arg in ("--exclude", name)]
    tests = subprocess.call(["../Scripts/heavy.sh", "cargo", "test", *flags, *filters], cwd="Core")
    return lint or tests


if __name__ == "__main__":
    sys.exit(native_checks())
