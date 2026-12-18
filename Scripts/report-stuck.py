#!/usr/bin/env python3
"""Runs a command, and says what it was doing if it gets stuck.

Usage: Scripts/report-stuck.py [--after SECONDS] COMMAND [ARGUMENT...]

A test run that deadlocks prints nothing until its job runs out of time, and leaves no reason. When
the command has printed nothing for SECONDS (300 unless given), this prints the stacks of the test
process and of every process the tests started, or of every process the command started when
there is no test process, ends them all and exits with 124. Otherwise it exits as the command did.
"""

import argparse
import os
import selectors
import signal
import subprocess
import sys

TEST_PROCESSES = ("swiftpm-testing", "xctest")


def started(leader):
    """The processes the command started, as (pid, parent, command), oldest first.

    That is the command's process group and everything descended from it: `swift test` runs the
    tests in a process group of their own, so the group alone would leave the test process out.
    """
    rows = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,pgid=,comm="], capture_output=True, text=True
    ).stdout
    processes = []
    for row in rows.splitlines():
        pid, parent, pgid, command = row.split(None, 3)
        processes.append((int(pid), int(parent), int(pgid), command))
    found = {pid for pid, _, pgid, _ in processes if pgid == leader}
    grown = True
    while grown:
        children = {pid for pid, parent, _, _ in processes if parent in found}
        grown = not children <= found
        found |= children
    return [(pid, parent, command) for pid, parent, _, command in processes if pid in found]


def end(leader):
    """Ends everything the command started, in whatever process group it runs."""
    for pid, _, _ in started(leader):
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def report(leader):
    processes = started(leader)
    # A test often waits for a process it started, a daemon that will not stop for one: the test's
    # stacks then show only the wait, and the reason is in the stacks of that process.
    tests = {pid for pid, _, command in processes if any(name in command for name in TEST_PROCESSES)}
    grown = bool(tests)
    while grown:
        children = {pid for pid, parent, _ in processes if parent in tests}
        grown = not children <= tests
        tests |= children
    for pid, _, command in [entry for entry in processes if entry[0] in tests] or processes:
        print(f"==> {os.path.basename(command)} ({pid})", flush=True)
        stacks = subprocess.run(["sample", str(pid), "2", "-mayDie"], capture_output=True, text=True)
        # The list of loaded libraries that follows the stacks says nothing about where it stopped.
        print((stacks.stdout or stacks.stderr).split("\nBinary Images:")[0], flush=True)


def main():
    parser = argparse.ArgumentParser(usage=__doc__.split("\n\n")[1].removeprefix("Usage: "))
    parser.add_argument("--after", type=float, default=300)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if not options.command:
        parser.error("no command to run")

    child = subprocess.Popen(
        options.command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True
    )

    def stop(number, _):
        os.killpg(child.pid, number)
        sys.exit(128 + number)

    signal.signal(signal.SIGINT, stop)
    signal.signal(signal.SIGTERM, stop)
    waiting = selectors.DefaultSelector()
    waiting.register(child.stdout, selectors.EVENT_READ)
    while True:
        if not waiting.select(options.after):
            print(f"==> nothing printed for {options.after:g} seconds; this is stuck:", flush=True)
            report(child.pid)
            end(child.pid)
            sys.exit(124)
        output = os.read(child.stdout.fileno(), 65536)
        if not output:
            break
        sys.stdout.buffer.write(output)
        sys.stdout.buffer.flush()
    code = child.wait()
    sys.exit(code if code >= 0 else 128 - code)


if __name__ == "__main__":
    main()
