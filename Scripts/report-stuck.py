#!/usr/bin/env python3
"""Runs a command, and says what it was doing if it gets stuck.

Usage: Scripts/report-stuck.py [--after SECONDS] COMMAND [ARGUMENT...]

A test run that deadlocks prints nothing until its job runs out of time, and leaves no reason. When
the command has printed nothing for SECONDS (300 unless given), this prints the stacks of the test
process, or of every process the command started when there is none, ends them all and exits with
124. Otherwise it exits as the command did.
"""

import argparse
import os
import selectors
import signal
import subprocess
import sys

TEST_PROCESSES = ("swiftpm-testing", "xctest")


def group(leader):
    """The processes the command started, as (pid, command), oldest first."""
    rows = subprocess.run(["ps", "-axo", "pid=,pgid=,comm="], capture_output=True, text=True).stdout
    found = []
    for row in rows.splitlines():
        pid, pgid, command = row.split(None, 2)
        if int(pgid) == leader:
            found.append((int(pid), command))
    return found


def report(leader):
    processes = group(leader)
    tests = [entry for entry in processes if any(name in entry[1] for name in TEST_PROCESSES)]
    for pid, command in tests or processes:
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
            os.killpg(child.pid, signal.SIGKILL)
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
