"""Run from the repository root with python3 -B Scripts/ci/test_swift_checks.py."""

import io
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import fleet_checks as fleet
import swift_checks as ci


class MacScheduling(unittest.TestCase):
    def test_one_pr_mac_runs_each_selected_check_once(self):
        for app in (False, True):
            for packages in (False, True):
                for release in (False, True):
                    checks = ci.matrix(app, {"*"} if packages else set(), set(), release)
                    for paths, expected in ((["README.md"], "none"), (["Makefile"], "demo"),
                                            (["Core/crates/tether-fleet/tests/cli.rs"], "rust"),
                                            (["Core/Cargo.lock"], "both")):
                        jobs = ci.mac_jobs("pull_request", paths, checks)
                        self.assertEqual(len(jobs), int(bool(checks) or expected != "none"))
                        for key, wanted in (("app", app), ("packages", packages), ("standalone", release)):
                            self.assertEqual(sum(job[key] for job in jobs), int(wanted))
                        if jobs:
                            self.assertEqual(jobs[0]["fleet"], expected)

    def test_post_merge_and_manual_swift_keep_independent_consumers(self):
        for event in ("push", "workflow_dispatch"):
            checks, _, _ = ci.plan(event, [])
            jobs = ci.mac_jobs(event, [], checks)
            self.assertEqual([job["name"] for job in jobs], ["macOS app", "Swift packages"])
            self.assertEqual([(job["app"], job["packages"]) for job in jobs], [(True, False), (False, True)])
            self.assertTrue(all(not job["standalone"] and job["fleet"] == "none" for job in jobs))

    def test_fleet_selection_preserves_workflow_paths_and_conservative_fallback(self):
        for path in ("Makefile", "Tools/panel-preview/build.sh", "Packages/TetherCore/Sources/A.swift",
                     "Core/Cargo.lock", "Core/crates/tether-fleet/tests/cli.rs", "Fleet/a",
                     "Scripts/fixtures/test_flow_simulator.py", ".github/actions/mac-build/action.yml",
                     ".github/workflows/fleet-host.yml", ".github/workflows/swift.yml"):
            self.assertTrue(fleet.host_required([path]), path)
        for path in ("README.md", "App/Sources/A.swift", "Packages/TetherCore/Tests/A.swift",
                     "Core/crates/tether-core/tests/cli.rs", "Tools/tether-middleware/index.mjs"):
            self.assertFalse(fleet.host_required([path]), path)
            self.assertEqual(fleet.mac_checks("pull_request", [path]), "none")
        self.assertTrue(fleet.host_required([]))
        self.assertEqual(fleet.mac_checks("pull_request", []), "both")

    def test_app_and_release_without_packages_prepare_only_one_build(self):
        files = ["Tools/panel-preview/build.sh"]
        checks, _, _ = ci.plan("pull_request", files)
        jobs = ci.mac_jobs("pull_request", files, checks)
        self.assertEqual(len(jobs), 1)
        self.assertTrue(jobs[0]["app"] and jobs[0]["standalone"])
        self.assertEqual(jobs[0]["fleet"], "demo")

    @patch.object(ci.subprocess, "run")
    def test_package_scratch_is_private_to_one_invocation(self, run):
        used = []

        def record(command, env):
            scratch = Path(env["TETHER_CI_SWIFT_SCRATCH"])
            self.assertTrue(scratch.is_dir())
            used.append(scratch)
            return subprocess.CompletedProcess(command, 0)

        run.side_effect = record
        ci.run_packages(["TetherCore", "TetherRemote"])
        self.assertEqual(used[0], used[1])
        self.assertFalse(used[0].exists())
        ci.run_packages([])
        self.assertNotEqual(used[1], used[2])
        self.assertFalse(used[2].exists())

    def test_fleet_node_suites_are_partitioned_without_omissions(self):
        root = Path("Scripts/fixtures")
        all_tests = {str(path) for pattern in ("*.test.mjs", "*/*.test.mjs") for path in root.glob(pattern)}
        self.assertCountEqual(fleet.portable_node() + fleet.MAC_NODE, all_tests)
        for name in ("heavy", "fleet-priority", "fleet-resources", "live-report"):
            self.assertIn(f"Scripts/fixtures/{name}.test.mjs", fleet.MAC_NODE)
        self.assertIn("Scripts/fixtures/ios-session/probe.test.mjs", fleet.portable_node())

    def test_only_portable_test_changes_can_skip_the_fleet_mac(self):
        files = ["Scripts/fixtures/fleet-listening.test.mjs", "Scripts/fixtures/test_flow_simulator.py"]
        self.assertTrue(fleet.portable_only("pull_request", files))
        self.assertEqual(ci.plan("pull_request", files)[0], [])
        self.assertFalse(fleet.portable_only("workflow_dispatch", files))
        self.assertFalse(fleet.portable_only("pull_request", []))
        for path in ("Scripts/fixtures/removed.test.mjs", "Scripts/fixtures/heavy.test.mjs",
                     "Scripts/fixtures/test_report_stuck.py", "Scripts/fixtures/fleet-resources.test.mjs",
                     "Scripts/fixtures/live-report.test.mjs", "Scripts/fixtures/fleet-resources.mjs",
                     "Scripts/test-flow-fleet.mjs", "Makefile"):
            self.assertFalse(fleet.portable_only("pull_request", files + [path]), path)

    def test_portable_fixtures_do_not_hide_native_or_demo_checks(self):
        files = ["Scripts/fixtures/test_flow_simulator.py"]
        self.assertEqual(fleet.mac_checks("pull_request", files), "none")
        self.assertEqual(fleet.mac_checks("workflow_dispatch", files), "both")
        self.assertEqual(fleet.mac_checks("pull_request", files + ["Scripts/fixtures/heavy.test.mjs"]), "demo")
        for path in ("Core/crates/tether-fleet/tests/cli.rs", "Core/Cargo.lock",
                     ".github/workflows/fleet-host.yml", ".github/workflows/swift.yml"):
            self.assertEqual(fleet.mac_checks("pull_request", files + [path]), "both", path)

    def test_fixture_and_middleware_edits_do_not_mask_app_or_shared_changes(self):
        files = ["Scripts/fixtures/test_check_fleet_slots.py", "Tools/tether-middleware/index.mjs"]
        self.assertEqual(ci.plan("pull_request", files)[0], [])
        app, _, _ = ci.plan("pull_request", files + ["App/Sources/Pane.swift"])
        self.assertEqual([check["target"] for check in app], ["test-app"])
        full, _, _ = ci.plan("pull_request", files + ["Scripts/build-standalone.sh"])
        self.assertEqual([check["target"] for check in full], ["test-app", "test-packages", "standalone"])


class PackageBindings(unittest.TestCase):
    @staticmethod
    def package(*dependencies, kinds=("regular", "test")):
        return {
            "dependencies": [{"fileSystem": [{"path": str(Path("Packages", dep).resolve())}]}
                             for dep in dependencies],
            "targets": [{"type": kind} for kind in kinds],
        }

    def test_inspect_only_reachable_packages_once(self):
        graph = {
            "TetherInspector": self.package("TetherCore", kinds=("executable", "regular", "test")),
            "TetherAndroid": self.package("TetherCore"),
            "TetherCore": self.package(),
        }
        with patch.object(ci, "manifest", side_effect=lambda folder: graph[folder.name]) as read:
            self.assertFalse(ci.tests_need_bindings(["TetherInspector", "TetherAndroid"]))
        self.assertCountEqual([call.args[0].name for call in read.call_args_list], graph.keys())

    def test_one_direct_or_transitive_binary_requires_bindings_for_the_run(self):
        graph = {
            "TetherCore": self.package(),
            "TetherDaemon": self.package("TetherHost"),
            "TetherHost": self.package("TetherRemote"),
            "TetherRemote": self.package(kinds=("binary", "regular", "test")),
        }
        with patch.object(ci, "manifest", side_effect=lambda folder: graph[folder.name]):
            self.assertTrue(ci.tests_need_bindings(["TetherRemote"]))
            self.assertTrue(ci.tests_need_bindings(["TetherCore", "TetherDaemon"]))

    @patch("sys.stdout", new_callable=io.StringIO)
    def test_uncertain_dependencies_keep_the_release_build(self, output):
        with patch.object(ci, "manifest") as read:
            for names in ([], ["*"], ["../outside"]):
                self.assertTrue(ci.tests_need_bindings(names))
            read.assert_not_called()
            for data in ({}, self.package(kinds=()), self.package(kinds=("plugin",)),
                         self.package("../elsewhere/TetherCore"),
                         dict(self.package(), dependencies=[{"sourceControl": [{}]}])):
                read.return_value = data
                self.assertTrue(ci.tests_need_bindings(["TetherInspector"]), data)
            for failure in (OSError(), ValueError(), subprocess.TimeoutExpired("swift", 60)):
                read.side_effect = failure
                self.assertTrue(ci.tests_need_bindings(["TetherInspector"]))
        self.assertIn("Preparing Release bindings", output.getvalue())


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
        self.assertEqual(fleet.mac_checks("pull_request", tests), "rust")
        self.assertEqual(fleet.mac_checks("pull_request", swift), "demo")
        for files in ([], tests + swift, ["Core/Cargo.lock"], ["Core/crates/tether-mcp/src/lib.rs"],
                      [".github/workflows/fleet-host.yml"], [".github/workflows/swift.yml"],
                      ["Scripts/ci/native_rust.py"], [".github/actions/mac-build/fleet/action.yml"]):
            self.assertEqual(fleet.mac_checks("pull_request", files), "both", files)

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
