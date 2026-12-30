"""Run from the repository root with python3 -B Scripts/ci/test_overlap_tests.py."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import overlap_tests

SCRIPT = Path(overlap_tests.__file__).resolve()


class OverlapTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.plan, self.results = self.root / "plan", self.root / "results"
        self.plan.mkdir()
        self.results.mkdir()
        self.program = self.root / "hub-0123456789abcdef"
        self.write(0)

    def write(self, code):
        """A test program that counts its runs, prints to both streams and exits with `code`."""
        self.program.write_text(
            f'#!/bin/sh\necho ran >> "{self.root}/runs"\necho "out $1 $KIND"\necho err >&2\nexit {code}\n')
        self.program.chmod(0o755)

    def runs(self):
        count = self.root / "runs"
        return len(count.read_text().splitlines()) if count.exists() else 0

    def cargo(self, *arguments, folder=None, **env):
        """What Cargo does with one program."""
        return subprocess.run(
            [sys.executable, "-B", SCRIPT, "run", str(self.program), *arguments], cwd=folder or self.root,
            env=dict({"PATH": os.environ["PATH"], "KIND": "unit"}, **env), stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, text=True)

    def ahead(self, *arguments):
        self.assertEqual(self.cargo(*arguments, TETHER_CI_TEST_PLAN=str(self.plan)).returncode, 0)
        self.assertEqual(self.runs(), 0, "listing a program must not run it")
        (path,) = self.plan.glob("*.json")
        return overlap_tests.start(json.loads(path.read_text()), self.results)

    def check(self, *arguments, **more):
        return self.cargo(*arguments, TETHER_CI_TEST_RESULTS=str(self.results), **more)

    def test_a_kept_result_stands_for_one_run(self):
        self.ahead("--quiet")
        first = self.check("--quiet")
        self.assertEqual((first.returncode, first.stdout), (0, "out --quiet unit\nerr\n"))
        self.assertEqual(self.runs(), 1)
        self.assertIn("runs now", self.check("--quiet").stdout)
        self.assertEqual(self.runs(), 2)

    def test_a_failure_is_reported_and_not_tried_again(self):
        self.write(101)
        self.ahead()
        self.assertEqual(self.check().returncode, 101)
        self.assertEqual(self.runs(), 1)

    def left(self, passed):
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            overlap_tests.left(self.results, passed)
        return printed.getvalue()

    def test_a_failure_that_cargo_did_not_get_to_is_printed(self):
        self.write(101)
        self.ahead("--quiet")
        self.assertIn("exit status 101:\nout --quiet unit", self.left(passed=False))

    def test_only_a_passing_check_warns_about_programs_that_ran_twice(self):
        self.ahead()
        self.assertNotIn("::warning::", self.left(passed=False))
        self.assertIn("::warning::1 test programs ran twice", self.left(passed=True))
        self.check()
        self.assertEqual(self.left(passed=True), "1 kept results were used.\n")

    def test_a_program_that_a_signal_ends_has_failed(self):
        self.program.write_text("#!/bin/sh\nkill -9 $$\n")
        self.ahead()
        self.assertEqual(self.check().returncode, 137)

    def test_a_result_is_not_used_for_anything_else(self):
        self.ahead("--quiet")
        folder = self.root / "elsewhere"
        folder.mkdir()
        for other in (self.check(), self.check("--quiet", KIND="other"), self.check("--quiet", folder=folder)):
            self.assertIn("runs now", other.stdout)
        self.write(3)  # built again
        self.assertEqual(self.check("--quiet").returncode, 3)
        self.assertEqual(self.runs(), 5)

    def test_without_results_the_program_just_runs(self):
        self.write(7)
        self.assertEqual(self.cargo("a").returncode, 7)
        self.assertEqual(self.runs(), 1)


if __name__ == "__main__":
    unittest.main()
