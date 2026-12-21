"""Run from the repository root with python3 -B Scripts/ci/test_swift_checks.py."""

import io
import subprocess
import unittest
from unittest.mock import patch

import swift_checks as ci


class Selection(unittest.TestCase):
    def targets(self, *paths):
        return [job["target"] for job in ci.matrix(*ci.select(paths))]

    def test_only_multiple_consumers_need_a_shared_build(self):
        for files, expected in (
            (["docs/cli.md", "Core/crates/x/tests/a.rs"], []),
            (["App/Sources/Pane.swift"], ["test-app"]),
            (["Packages/TetherCore/Tests/A.swift"], ["test-packages"]),
            (["Core/crates/tether-cli/skill/tether/SKILL.md"], ["test-app", "standalone"]),
        ):
            jobs, _, _ = ci.plan("pull_request", files)
            self.assertEqual([job["target"] for job in jobs], expected, files)

    def test_standalone_paths_and_unknown_merge_keep_release_coverage(self):
        for path in ("Core/Cargo.lock", "Packages/TetherCore/Sources/A.swift", "Fleet/Web/a.js",
                     "Tools/panel-preview/build.sh", "Tools/tether-distribution/a", "Makefile",
                     "Scripts/build-core.sh", ".github/actions/mac-build/bindings/action.yml",
                     ".github/workflows/standalone.yml", ".github/workflows/swift.yml", None):
            files = ["Packages/TetherCore/Tests/A.swift", path] if path else []
            jobs, _, _ = ci.plan("pull_request", files)
            self.assertEqual([job["target"] for job in jobs],
                             ["test-app", "test-packages", "standalone"], path)

    def test_push_and_manual_swift_runs_leave_standalone_to_its_own_dispatch(self):
        for event in ("push", "workflow_dispatch"):
            jobs, sources, _ = ci.plan(event, ["Makefile"])
            self.assertEqual([job["target"] for job in jobs], ["test-app", "test-packages"])
            self.assertEqual(sources, {"*"})

    def test_docs_and_rust_integration_tests_need_no_swift_runner(self):
        self.assertEqual(self.targets("README.md", "docs/cli.md", "Core/crates/x/tests/a.rs"), [])

    def test_linux_checks_do_not_request_swift_or_release_builds(self):
        files = [".github/workflows/core.yml", ".github/actions/fleet-flow/run.sh",
                 "Tools/tether-middleware/src/index.mjs"]
        jobs, _, _ = ci.plan("pull_request", files)
        self.assertEqual(jobs, [])
        jobs, _, tests = ci.plan("pull_request", files + ["Packages/TetherCore/Tests/A.swift"])
        self.assertEqual([job["target"] for job in jobs], ["test-packages"])
        self.assertEqual(tests, {"TetherCore"})

    def test_fleet_reuses_its_mac_for_native_rust(self):
        tests = ["Core/crates/tether-fleet/tests/cli/external.rs"]
        swift = ["Packages/TetherRemote/Sources/Server.swift"]
        self.assertEqual(ci.fleet_checks(tests), "rust")
        self.assertEqual(ci.fleet_checks(swift), "demo")
        for files in ([], tests + swift, ["Core/Cargo.lock"], ["Core/crates/tether-mcp/src/lib.rs"],
                      [".github/workflows/fleet-host.yml"]):
            self.assertEqual(ci.fleet_checks(files), "both", files)

    def test_app_only(self):
        self.assertEqual(self.targets("App/Sources/Pane.swift", "README.md"), ["test-app"])

    def test_test_only_does_not_spread_to_consumers(self):
        files = ["Packages/TetherCore/Tests/A.swift"]
        self.assertEqual(self.targets(*files), ["test-packages"])
        _, sources, tests = ci.select(files)
        self.assertEqual(ci.affected(sources, tests), ["TetherCore"])

    def test_unknown_or_missing_inputs_run_everything(self):
        for files in ([], ["Makefile"], ["Packages/Removed/Sources/A.swift"],
                      ["Packages/TetherCore/Package.swift"], ["Fleet/Web/page.js"],
                      ["Packages/TetherRemote/Web/src/app.ts"], ["Scripts/build-core.sh"]):
            self.assertEqual(self.targets(*files), ["test-app", "test-packages"])
            self.assertEqual(ci.select(files)[1], {"*"})

    def test_source_changes_reach_indirect_consumers_even_with_test_edits(self):
        graph = {"TetherCore": set(), "TetherRemote": {"TetherCore"},
                 "TetherAgent": {"TetherRemote"}, "TetherOther": set()}
        app, sources, tests = ci.select(["Packages/TetherCore/Sources/Core.swift",
                                         "Packages/TetherRemote/Tests/A.swift"])
        self.assertTrue(app)
        with patch.object(ci, "dependencies", return_value=graph):
            self.assertEqual(ci.affected(sources, tests), ["TetherAgent", "TetherCore", "TetherRemote"])

    def test_rust_changes_cover_both_ffi_consumers(self):
        app, sources, _ = ci.select(["Core/crates/tether-core/src/ax_refs.rs"])
        self.assertTrue(app)
        self.assertEqual(sources, {"TetherAgent", "TetherRemote"})

    @patch("sys.stdout", new_callable=io.StringIO)
    def test_missing_or_broken_graph_falls_back_to_the_full_suite(self, output):
        for error in (ValueError(), subprocess.CalledProcessError(1, "swift")):
            with patch.object(ci, "dependencies", side_effect=error):
                self.assertEqual(ci.affected({"TetherRemote"}, set()), [])

        self.assertIn("Running all packages", output.getvalue())

    @patch.object(ci.subprocess, "check_output")
    def test_merge_diff_uses_the_base_parent_and_preserves_unusual_paths(self, command):
        command.side_effect = [b"head base other", b"docs/before\0App/after\nname\0"]
        self.assertEqual(ci.changed_files(), ["docs/before", "App/after\nname"])
        self.assertIn("--no-renames", command.call_args.args[0])
        self.assertEqual(command.call_args.args[0][-2:], ["HEAD^1", "HEAD"])

    @patch.object(ci.subprocess, "run")
    def test_failure_propagates_after_remaining_suites_run(self, run):
        run.side_effect = [subprocess.CompletedProcess([], code) for code in (1, 0)]
        with self.assertRaisesRegex(SystemExit, "TetherAgent"):
            ci.run_packages(["TetherAgent", "TetherRemote"])
        self.assertEqual(run.call_count, 2)

    @patch.object(ci.subprocess, "run")
    def test_reject_unexpected_package_name(self, run):
        with self.assertRaises(ValueError):
            ci.run_packages(["../outside"])
        run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
