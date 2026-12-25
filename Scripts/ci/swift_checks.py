"""Select the Mac checks: what a PR changed, or everything after a merge and on request."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

import fleet_checks

# Tested on the Mac that also tests the app, so that a pull request's two Macs finish at about the
# same time. Every other package, a new one included, is tested on the other Mac.
BESIDE_APP = {
    "TetherCore", "TetherInspector", "TetherSimulator", "TetherViewInspector", "TetherViewProbe",
    "TetherWebInspector",
}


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
        elif path in (".github/workflows/rules.yml", "Scripts/check-rules.mjs"):
            continue  # The Rules workflow runs on Linux alone.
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


def mac_jobs(event, files):
    """A pull request gets at most two Macs. Release and Fleet host checks follow the merge."""
    app, sources, tests = select(files if event == "pull_request" else [])
    jobs = []

    def add(name, app=False, packages="none", standalone=False, fleet="none"):
        jobs.append(dict(name=name, app=app, packages=packages, standalone=standalone, fleet=fleet))

    if app:
        add("macOS app", app=True, packages="beside-app" if sources else "none")
    if sources or tests:
        add("Swift packages", packages="others" if app and sources else "all")
    if event != "pull_request":
        add("Release build and first start", standalone=True)
        # After a merge the Core workflow runs the native Rust checks on a Mac of its own.
        add("Fleet host", fleet="both" if event == "workflow_dispatch" else "demo")
    return jobs, sources, tests


def manifest(directory):
    """Ask SwiftPM on the Mac for targets and paths, including those computed in Swift."""
    return json.loads(subprocess.check_output(
        ["Scripts/heavy.sh", "swift", "package", "--package-path", str(directory), "dump-package"],
        timeout=60,
    ))


def local_dependencies(package):
    root = Path("Packages").resolve()
    for item in package["dependencies"]:
        (dependency,) = item["fileSystem"]
        path = Path(dependency["path"]).resolve()
        if path.parent != root:
            raise ValueError("Unexpected Swift package path")
        yield path.name


def dependencies():
    return {path.parent.name: set(local_dependencies(manifest(path.parent)))
            for path in sorted(Path("Packages").glob("*/Package.swift"))}


def tests_need_bindings(tests):
    """For test-only PRs, follow dependencies from the selected suites to binary targets."""
    if not tests:
        return True
    pending = set(tests)
    visited = set()
    try:
        while pending:
            name = pending.pop()
            if not re.fullmatch(r"Tether[A-Za-z0-9]+", name):
                return True
            package = manifest(Path("Packages", name))
            targets = package["targets"]
            if not targets or any(t["type"] not in ("regular", "executable", "test") for t in targets):
                return True
            visited.add(name)
            pending.update(set(local_dependencies(package)) - visited)
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError):
        print("::warning::Cannot verify Swift package dependencies. Preparing Release bindings.")
        return True
    return False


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


def shard(packages, which):
    """Limit the affected packages, or all when there are none, to one Mac's part."""
    if which == "all":
        return packages
    if which not in ("beside-app", "others"):
        raise ValueError("unexpected part of the packages")
    names = packages or sorted(path.parent.name for path in Path("Packages").glob("*/Tests"))
    return [name for name in names if (name in BESIDE_APP) == (which == "beside-app")]


def run_packages(packages):
    # Share compiler outputs only within this checkout and this serial invocation.
    # Each manifest still runs its own test bundle and Makefile watchdog.
    with tempfile.TemporaryDirectory(prefix="tether-swift-") as scratch:
        env = dict(os.environ, TETHER_CI_SWIFT_SCRATCH=scratch)
        failed = []
        for name in packages or [""]:
            if name and not re.fullmatch(r"Tether[A-Za-z0-9]+", name):
                raise ValueError("unexpected package name")
            result = subprocess.run(["make", "-o", "bindings", "test-packages", f"PACKAGE={name}"], env=env)
            if result.returncode:
                failed.append(name or "full suite")
    if failed:
        sys.exit("Failed Swift packages: " + ", ".join(failed))


if __name__ == "__main__":
    if sys.argv[1:] == ["test-packages"]:
        packages = affected(set(os.environ["SOURCES"].split()), set(os.environ["TESTS"].split()))
        part = shard(packages, os.environ["PART"])
        # An empty list asks run_packages for every package.
        if part or os.environ["PART"] == "all":
            run_packages(part)
        else:
            print("None of the affected packages is tested on this Mac.")
    elif sys.argv[1:] == ["check-bindings"]:
        required = tests_need_bindings(os.environ["TESTS"].split())
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"required={str(required).lower()}", file=output)
    else:
        event = os.environ["GITHUB_EVENT_NAME"]
        files = changed_files() if event == "pull_request" else []
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            jobs, sources, tests = mac_jobs(event, files)
            fixtures = event == "pull_request" and fleet_checks.host_required(files)
            print(f"fixtures={str(fixtures).lower()}", file=output)
            print(f"run={'true' if jobs else 'false'}", file=output)
            print("matrix=" + json.dumps({"include": jobs}), file=output)
            print("sources=" + " ".join(sorted(sources)), file=output)
            print("tests=" + " ".join(sorted(tests)), file=output)
