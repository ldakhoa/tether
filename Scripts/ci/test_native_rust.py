"""Test the Mac subset without invoking Cargo or relying on the host platform."""

import io
import os
import subprocess
import unittest
from unittest.mock import patch

import native_rust as ci


class NativeRust(unittest.TestCase):
    graph = {
        "tether-hub": {"tether-hub-link"},
        "tether-hub-link": {"wire"},
        "wire": set(),
        "tether-net": set(),
        "tether-core": set(),
        "new-crate": set(),
    }

    def test_include_reverse_dependencies_and_never_exclude_unknown_or_native_crates(self):
        self.assertEqual(ci.exclusions(["Core/crates/wire/src/lib.rs"], self.graph), ["tether-net"])
        self.assertEqual(ci.exclusions(["Core/crates/tether-net/tests/a.rs"], self.graph), ["tether-hub"])
        self.assertEqual(ci.exclusions(["Core/crates/tether-core/src/lib.rs"], self.graph),
                         ["tether-hub", "tether-net"])

    def test_shared_or_unknown_inputs_keep_all_checks(self):
        for path in ("Core/Cargo.lock", "Core/crates/tether-net/Cargo.toml", "Core/.cargo/config.toml",
                     "Core/crates/removed/src/lib.rs", "Scripts/check.sh", ".github/workflows/core.yml",
                     "rust-toolchain.toml", "unknown/files.txt"):
            self.assertEqual(ci.exclusions(["Core/crates/wire/src/lib.rs", path], self.graph), [], path)
        self.assertEqual(ci.exclusions([], self.graph), [])
        self.assertEqual(ci.exclusions(["Core/crates/wire/src/lib.rs"], {"wire": {"unknown"}}), [])

    @patch("sys.stdout", new_callable=io.StringIO)
    @patch("subprocess.call", return_value=1)
    def test_manual_and_metadata_failure_run_the_full_check_and_propagate_errors(self, call, output):
        for event in ("pull_request", "workflow_dispatch"):
            with patch.dict(os.environ, GITHUB_EVENT_NAME=event), patch.object(
                ci, "changed_files", return_value=["Core/crates/wire/src/lib.rs"]
            ), patch.object(ci, "workspace", side_effect=subprocess.CalledProcessError(1, "cargo")):
                self.assertEqual(ci.native_checks(), 1)
                call.assert_called_once_with(["Scripts/check.sh"])
                call.reset_mock()
        self.assertEqual(output.getvalue().count("Running the full Mac check"), 1)

    @patch.dict(os.environ, GITHUB_EVENT_NAME="pull_request", JOBS="4")
    @patch.object(ci, "changed_files", return_value=["Core/crates/wire/src/lib.rs"])
    @patch.object(ci, "workspace", return_value=graph)
    def test_preserve_all_native_lints_and_independent_failures(self, workspace, files):
        for codes in ((1, 0), (0, 1), (0, 0)):
            with patch("subprocess.call", side_effect=codes) as call:
                self.assertEqual(ci.native_checks(), max(codes))
                lint, tests = [args.args[0] for args in call.call_args_list]
                self.assertIn("--all-targets", lint)
                self.assertNotIn("--exclude", lint)
                self.assertIn("--workspace", tests)
                self.assertEqual(tests[-2:], ["--exclude", "tether-net"])


if __name__ == "__main__":
    unittest.main()
