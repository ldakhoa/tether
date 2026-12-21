"""Select Mac checks for a PR's merge commit. Pushes and manual runs verify everything."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys

import fleet_checks


def changed_files():
    # Compare the synthetic merge with its base parent, including deletions and
    # both sides of renames. An unexpected checkout gets the full suite.
    parents = subprocess.check_output(["git", "rev-list", "--parents", "-1", "HEAD"]).split()
    if len(parents) != 3:
        return []
    diff = subprocess.check_output(
        ["git", "diff", "--no-renames", "--name-only", "-z", "HEAD^1", "HEAD"]
    )
    return [name.decode(errors="replace") for name in diff.split(b"\0") if name]


def select(files):
    """Return the app flag, changed package sources and changed package tests."""
    app = False
    sources, tests = set(), set()
    full = True, {"*"}, set()
    if not files:
        return full
    for path in files:
        if path.startswith(("App/", "Design/", "Tools/panel-preview/")) or path in (
            "Project.swift", "Tuist.swift", "mise.toml", ".package.resolved"
        ):
            app = True
        elif fleet_checks.fixture_test(path):
            continue  # Fleet host exercises these tests.
        elif path.startswith(("docs/", ".github/ISSUE_TEMPLATE/", ".claude/")) or (
            "/" not in path and path.endswith(".md")
        ):
            continue
        elif path == ".github/workflows/core.yml" or path.startswith((
            ".github/actions/fleet-flow/", "Tools/tether-middleware/",
        )):
            continue  # The Core workflow checks these without building Swift.
        elif re.fullmatch(r"Core/crates/[^/]+/tests/.+", path):
            continue  # Rust integration tests run in Core and, for the Fleet CLI, on its Mac.
        elif path.startswith("Core/crates/tether-cli/skill/"):
            app = True  # The app bundles the agent guide.
        elif re.fullmatch(r"Core/crates/[^/]+/src/.+", path):
            # Both Rust libraries enter Swift through these packages.
            app = True
            sources.update(("TetherAgent", "TetherRemote"))
        elif match := re.fullmatch(r"Packages/(Tether[A-Za-z0-9]+)/(Sources|Tests)/.+", path):
            name, kind = match.groups()
            if not Path("Packages", name, "Tests").is_dir():
                return full
            if kind == "Tests":
                tests.add(name)
            else:
                app = True
                sources.add(name)
        else:
            # Manifests, shared tools, bundled web content and new inputs can affect both.
            return full
    return app, sources, tests


def standalone(files):
    """Preserve the standalone PR paths when scheduling it beside the Swift consumers."""
    if not files:
        return True
    for path in files:
        if fleet_checks.fixture_test(path):
            continue
        if re.fullmatch(r"(Packages/[^/]+/Tests|Core/crates/[^/]+/tests)/.+", path):
            continue
        if path.startswith((
            "Core/", "Packages/", "Tools/panel-preview/", ".github/actions/mac-build/",
            "Fleet/Web/", "Scripts/", "Tools/tether-distribution/",
        )) or path in ("Makefile", ".github/workflows/standalone.yml", ".github/workflows/swift.yml"):
            return True
    return False


def matrix(app, sources, tests, release=False):
    jobs = []
    if app:
        jobs.append({"name": "macOS app", "target": "test-app"})
    if sources or tests:
        jobs.append({"name": "Swift packages", "target": "test-packages"})
    if release:
        jobs.append({"name": "Release build and first start", "target": "standalone"})
    return jobs


def plan(event, files):
    app, sources, tests = select(files if event == "pull_request" else [])
    jobs = matrix(app, sources, tests, event == "pull_request" and standalone(files))
    return jobs, sources, tests


def runners(checks):
    """Use the same Mac for the app and standalone, keeping package tests independent."""
    targets = {check["target"] for check in checks}
    app = "test-app" in targets
    release = "standalone" in targets
    jobs = []
    if app or release:
        names = [check["name"] for check in checks if check["target"] != "test-packages"]
        jobs.append({"name": " + ".join(names), "app": app, "standalone": release, "packages": False})
    if "test-packages" in targets:
        jobs.append({"name": "Swift packages", "app": False, "standalone": False, "packages": True})
    return jobs


def dependencies():
    """Ask SwiftPM on the Mac for local paths, including ones constructed in Swift code."""
    graph = {}
    for manifest in sorted(Path("Packages").glob("*/Package.swift")):
        directory = manifest.parent
        data = subprocess.check_output(
            ["Scripts/heavy.sh", "swift", "package", "--package-path", str(directory), "dump-package"],
            timeout=60,
        )
        graph[directory.name] = {
            Path(item["fileSystem"][0]["path"]).name
            for item in json.loads(data)["dependencies"] if "fileSystem" in item
        }
    return graph


def affected(sources, tests):
    """Only production changes propagate. An empty selection here means run every package."""
    if "*" in sources:
        return []
    if sources:
        try:
            graph = dependencies()
            if not sources <= graph.keys():
                raise ValueError("missing package")
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, IndexError, TypeError):
            print("::warning::Could not resolve Swift dependencies. Running all packages.")
            return []
        while True:
            more = {name for name, deps in graph.items() if deps & sources} - sources
            if not more:
                break
            sources = sources | more
    return sorted(sources | tests)


def run_packages(packages):
    # The workflow has already restored or built both bindings. Keep the Makefile's
    # serial suites, watchdog and warnings-as-errors for each selected package.
    failed = []
    for name in packages or [""]:
        if name and not re.fullmatch(r"Tether[A-Za-z0-9]+", name):
            raise ValueError("unexpected package name")
        result = subprocess.run(["make", "-o", "bindings", "test-packages", f"PACKAGE={name}"])
        if result.returncode:
            failed.append(name or "full suite")
    if failed:
        sys.exit("Failed Swift packages: " + ", ".join(failed))


if __name__ == "__main__":
    if sys.argv[1:] == ["test-packages"]:
        run_packages(affected(set(os.environ["SOURCES"].split()), set(os.environ["TESTS"].split())))
    else:
        event = os.environ["GITHUB_EVENT_NAME"]
        files = changed_files() if event == "pull_request" else []
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            if sys.argv[1:] == ["fleet"]:
                print(f"checks={fleet_checks.mac_checks(event, files)}", file=output)
                sys.exit(0)
            checks, sources, tests = plan(event, files)
            jobs = runners(checks)
            print(f"run={'true' if jobs else 'false'}", file=output)
            print(f"share={'true' if len(jobs) > 1 else 'false'}", file=output)
            print("matrix=" + json.dumps({"include": jobs}), file=output)
            print("sources=" + " ".join(sorted(sources)), file=output)
            print("tests=" + " ".join(sorted(tests)), file=output)
