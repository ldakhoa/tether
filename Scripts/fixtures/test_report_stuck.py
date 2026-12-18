#!/usr/bin/env python3
"""Checks Scripts/report-stuck.py: run it directly, on macOS."""

import os
import subprocess
import sys
import unittest

SCRIPT = os.path.join(os.path.dirname(__file__), "..", "report-stuck.py")


def run(*arguments):
    return subprocess.run(
        [sys.executable, SCRIPT, *arguments], capture_output=True, text=True, timeout=60
    )


class ReportStuck(unittest.TestCase):
    def test_a_command_that_ends_keeps_its_output_and_code(self):
        ended = run("--after", "20", "sh", "-c", "echo out; echo err >&2; exit 7")
        self.assertEqual((ended.returncode, ended.stdout), (7, "out\nerr\n"))

    def test_a_command_that_keeps_printing_is_left_alone(self):
        ended = run("--after", "2", "sh", "-c", "for i in 1 2 3 4 5 6; do echo $i; sleep 0.5; done")
        self.assertEqual(ended.returncode, 0)

    def test_a_stuck_command_is_described_and_ended(self):
        ended = run("--after", "1", "sh", "-c", "echo $$; sleep 300")
        self.assertEqual(ended.returncode, 124)
        self.assertIn("this is stuck", ended.stdout)
        self.assertIn("Call graph", ended.stdout)
        self.assertNotIn("Binary Images", ended.stdout)
        leader = int(ended.stdout.split("\n")[0])
        left = subprocess.run(["pgrep", "-g", str(leader)], capture_output=True, text=True).stdout
        self.assertEqual(left, "")

    def test_a_stuck_process_in_a_group_of_its_own_is_described_and_ended_too(self):
        # `swift test` starts the test process in a new process group, as this command does.
        start = (
            "import subprocess, time\n"
            "child = subprocess.Popen(['sleep', '300'], start_new_session=True)\n"
            "print(child.pid, flush=True)\n"
            "time.sleep(300)\n"
        )
        ended = run("--after", "1", sys.executable, "-c", start)
        self.assertEqual(ended.returncode, 124)
        apart = int(ended.stdout.split("\n")[0])
        self.assertIn(f"==> sleep ({apart})", ended.stdout)
        with self.assertRaises(ProcessLookupError):
            os.kill(apart, 0)


if __name__ == "__main__":
    unittest.main()
