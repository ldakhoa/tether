"""Run the Rust test programs side by side before Scripts/check.sh asks for their results.

`cargo test` starts one test program after another, and most of ours spend their time waiting. This
changes when they run and nothing else: Cargo says which programs there are and how it starts each
one, every program runs once in full, and check.sh still decides what passes.

    overlap_tests.py ahead   build the tests, run every program and keep its output and exit status
    overlap_tests.py run     Cargo's runner: record a program while `ahead` lists them, and
                             afterwards print a kept result and exit with its status
    overlap_tests.py left    print the failures Cargo did not get to, as it stops at the first one,
                             and warn about results that a passing check.sh never asked for

A result counts for the same file, arguments, folder and environment only, and only once. Whatever
has none, such as a program built again since, runs as it does without this script. A failure is
kept like any other result: a test that fails beside others has to be repaired, not run again.
"""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

PLAN = "TETHER_CI_TEST_PLAN"
RESULTS = "TETHER_CI_TEST_RESULTS"
# They differ between the two Cargo calls and say nothing about the test.
OURS = (PLAN, RESULTS, "_", "SHLVL", "OLDPWD", "PWD")
AT_ONCE = 4
# They measure how the hub copes with more password checks than the processor can do, so they need
# all of it. check.sh runs them, with nothing beside them.
ALONE = ("authority",)
# These take longest, so they start first. The order changes no result, and a name that is gone
# does no harm.
FIRST = ("library", "cli", "real_hub", "device", "tether_cli", "tether_fleet_client", "tether_hub")


def program(arguments):
    """How Cargo starts one test program, and which build of it."""
    env = {name: value for name, value in os.environ.items() if name not in OURS}
    file = os.stat(arguments[0])
    return {"arguments": arguments, "folder": os.getcwd(), "env": env,
            "file": [file.st_ino, file.st_size, file.st_mtime_ns]}


def key(item):
    return hashlib.sha256(json.dumps(item, sort_keys=True).encode()).hexdigest()


def run(arguments):
    """Stand between Cargo and one test program."""
    if plan := os.environ.get(PLAN):
        item = program(arguments)
        Path(plan, key(item) + ".json").write_text(json.dumps(item))
        return 0
    if results := os.environ.get(RESULTS):
        kept = Path(results, key(program(arguments)))
        try:
            # Taken away first, so that no result can count twice.
            status = kept.with_suffix(".status").rename(kept.with_suffix(".used"))
        except FileNotFoundError:
            print("No result was kept for this program, so it runs now.", flush=True)
        else:
            sys.stdout.buffer.write(kept.with_suffix(".out").read_bytes())
            sys.stdout.flush()
            return int(status.read_text())
    os.execv(arguments[0], arguments)


def name(item):
    return Path(item["arguments"][0]).name.rsplit("-", 1)[0]


def start(item, results):
    began = time.monotonic()
    kept = Path(results, key(item))
    env = {"PWD": str(Path("Core").resolve()), **item["env"]}  # where check.sh starts Cargo
    with open(kept.with_suffix(".out"), "wb") as out:
        code = subprocess.run(item["arguments"], cwd=item["folder"], env=env, stdin=subprocess.DEVNULL,
                              stdout=out, stderr=subprocess.STDOUT).returncode
    # A program that a signal ended has a negative code here. Cargo has to see a failure.
    kept.with_suffix(".status").write_text(str(code if code >= 0 else 128 - code))
    return time.monotonic() - began, code, name(item)


def ahead(plan, results, jobs):
    for folder in (plan, results):
        folder.mkdir(parents=True)
    # check.sh puts these two folders first. With another PATH no result would be the right one.
    path = f"/opt/homebrew/bin:{os.environ['HOME']}/.cargo/bin:{os.environ['PATH']}"
    # Doc tests are built as they run, so check.sh runs them.
    listed = subprocess.run(
        ["cargo", "test", "--locked", "-j", jobs, "--workspace", "--lib", "--bins", "--tests"],
        cwd="Core", env=dict(os.environ, PATH=path, **{PLAN: str(plan)}),
    )
    if listed.returncode:
        # check.sh meets the same error, and reports it with those of its other checks.
        print("::warning::The tests did not build. Scripts/check.sh reports why.")
        return
    items = [json.loads(path.read_text()) for path in sorted(plan.glob("*.json"))]
    items = [item for item in items if name(item) not in ALONE]
    items.sort(key=lambda item: FIRST.index(name(item)) if name(item) in FIRST else len(FIRST))
    began = time.monotonic()
    with ThreadPoolExecutor(AT_ONCE) as pool:
        done = sorted(pool.map(lambda item: start(item, results), items), reverse=True)
    print(f"{len(done)} test programs took {time.monotonic() - began:.0f} s side by side, "
          f"{sum(seconds for seconds, _, _ in done):.0f} s one after another.")
    for seconds, code, title in done:
        if code or seconds >= 10:
            print(f"{seconds:6.1f} s  {title}{f', exit status {code}' if code else ''}")


def left(results, passed):
    unused = sorted(results.glob("*.status"))
    print(f"{len(list(results.glob('*.used')))} kept results were used.")
    for status in unused:
        if status.read_text() != "0":
            print(f"Cargo stopped before this failure, exit status {status.read_text()}:")
            print(status.with_suffix(".out").read_text(errors="replace"))
    # Nothing went unchecked, since check.sh ran those programs itself, but their time was lost.
    if passed and unused:
        print(f"::warning::{len(unused)} test programs ran twice: Cargo started them differently for Scripts/check.sh.")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        sys.exit(run(sys.argv[2:]))
    kept = Path(os.environ[RESULTS])
    if sys.argv[1] == "left":
        left(kept, os.environ["CHECKS"] == "success")
    else:
        ahead(Path(os.environ["RUNNER_TEMP"], "test-plan"), kept, os.environ.get("JOBS", "4"))
