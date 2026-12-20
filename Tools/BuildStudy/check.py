"""Compare SwiftPM and Bazel in a disposable checkout with native bindings prepared."""

import argparse
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import time

BAZEL = os.environ.get("BAZELISK", "bazelisk")
CACHE = os.environ.get("BAZEL_STUDY_CACHE")
FLAGS = [f"--disk_cache={CACHE}"] if CACHE else []
PACKAGES = [
    ("TetherCore", "TetherCore", "//:TetherCore"),
    ("TetherRecording", "TetherRecording", "//:TetherRecording"),
    ("TetherRemote", "TetherRemoteKit", "//Packages/TetherRemote:TetherRemoteKit"),
]


def measure(tool, packages, fresh=None):
    before = time.monotonic()
    if tool == "SwiftPM":
        for package, target, _ in packages:
            scratch = ["--scratch-path", str(fresh / package)] if fresh else []
            subprocess.run([
                "swift", "build", "--package-path", f"Packages/{package}", "--target", target,
                *scratch, "-j", "6", "-Xswiftc", "-warnings-as-errors",
            ], check=True)
    else:
        startup = [f"--output_base={fresh / 'bazel'}"] if fresh else []
        subprocess.run([BAZEL, *startup, "build", *FLAGS, *(label for _, _, label in packages)], check=True)
    return time.monotonic() - before


def compare(label, packages, repetitions=1, change=None, fresh=None):
    times = {"SwiftPM": [], "Bazel": []}
    for index in range(repetitions):
        if change:
            change(index)
        for tool in (list(times) if index % 2 == 0 else reversed(times)):
            times[tool].append(measure(tool, packages, fresh))
    row = f"| {label} | {statistics.median(times['SwiftPM']):.2f} | {statistics.median(times['Bazel']):.2f} |"
    print(row, flush=True)
    return row


def compare_edit(label, packages, relative_path, old, new):
    # Use only on a disposable checkout. Restore the source even when a build fails.
    path = Path(relative_path)
    original = current = path.read_text()
    if original.count(old) != 1:
        sys.exit(f"Update the edit fixture for {path} before comparing builds.")

    def change(index):
        nonlocal current
        if path.read_text() != current:
            sys.exit(f"Concurrent change to {path}")
        current = original.replace(old, new.replace("INDEX", str(index + 1)))
        path.write_text(current)

    try:
        return compare(label, packages, 3, change)
    finally:
        if path.read_text() != current:
            sys.exit(f"Concurrent change to {path}, leaving it untouched.")
        path.write_text(original)


def tests():
    suites = ["TetherCoreTests", "TetherRecordingTests", "RemoteKitTests"]
    subprocess.run([BAZEL, "test", *FLAGS, "--nocache_test_results", "--keep_going",
                    *(f"//:{suite}" for suite in suites)], check=True)
    logs = Path(subprocess.check_output([BAZEL, "info", "bazel-testlogs"], text=True).strip())
    for suite in suites:
        output = (logs / suite / "test.log").read_text()
        result = re.search(r"Test run with ([1-9][0-9]*) tests? .*passed", output)
        if not result:
            sys.exit(f"No passing Swift Testing run in {suite}")
        print(f"{suite} passed {result[1]} tests.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--edits", action="store_true", help="Measure edits on a disposable hosted runner.")
    parser.add_argument("--fresh-outputs", type=Path, help="Rebuild with new output directories and the same disk cache.")
    args = parser.parse_args()
    if os.environ.get("TETHER_HEAVY_HELD") != "1":
        sys.exit("Run this with Scripts/heavy.sh from the repository root.")
    if args.edits and os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("Source edits are reserved for disposable hosted runners.")
    if args.fresh_outputs:
        if not CACHE or not args.fresh_outputs.is_absolute():
            sys.exit("Fresh outputs need an absolute directory and BAZEL_STUDY_CACHE.")
        outputs = [package for package, _, _ in PACKAGES] + ["bazel/action_cache"]
        if any((args.fresh_outputs / name).exists() for name in outputs):
            sys.exit("Choose a fresh output directory for the cache comparison.")
    rows = [
        "### Build times in seconds",
        "The first build includes any restored caches. Unchanged and edited builds show the median of three runs.",
        "",
        "| Requested products | SwiftPM | Bazel |",
        "| --- | ---: | ---: |",
        compare("First build of all three libraries", PACKAGES),
        compare("No changes", PACKAGES, 3),
    ]
    if args.fresh_outputs:
        rows.append(compare("Fresh outputs with Bazel disk cache", PACKAGES, fresh=args.fresh_outputs))
    if args.edits:
        rows.append(compare_edit(
            "Recording implementation change", PACKAGES[1:2],
            "Packages/TetherRecording/Sources/TetherRecording/RecordingOptions.swift",
            "public var fileExtension: String { rawValue }",
            'public var fileExtension: String { rawValue + String(repeating: "x", count: INDEX) }',
        ))
        # Prime both tools with the restored Recording file before the Core edit.
        for tool in ("SwiftPM", "Bazel"):
            measure(tool, PACKAGES[1:2])
        rows.append(compare_edit(
            "Core change with Recording as a consumer", PACKAGES[:2],
            "Packages/TetherCore/Sources/TetherCore/DeviceLanguage.swift",
            r'region.map { "\(language)-\($0)" } ?? language',
            r'region.map { "\(language)-\($0)" } ?? language + "INDEX"',
        ))
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
            print("\n".join(rows), file=summary)
    tests()


if __name__ == "__main__":
    main()
