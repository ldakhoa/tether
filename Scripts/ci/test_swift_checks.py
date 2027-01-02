"""Run from the repository root with python3 -B Scripts/ci/test_swift_checks.py."""

import io
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import fleet_checks as fleet
import swift_checks as ci


class MacScheduling(unittest.TestCase):
    def names(self, event, *paths):
        return [job["name"] for job in ci.mac_jobs(event, list(paths))[0]]

    def test_a_pull_request_splits_app_and_packages_and_leaves_the_rest_for_the_merge(self):
        for path in ("Core/Cargo.lock", "Packages/TetherCore/Sources/A.swift", "Makefile",
                     ".github/workflows/swift.yml", "Scripts/build-standalone.sh"):
            jobs, _, _ = ci.mac_jobs("pull_request", [path])
            self.assertEqual([(job["app"], job["packages"]) for job in jobs],
                             [(True, "beside-app"), (False, "others")], path)
            self.assertTrue(all(not job["standalone"] and job["fleet"] == "none" for job in jobs))

    def test_one_mac_is_enough_for_a_small_change(self):
        for paths, expected in ((["docs/cli.md", "Core/crates/x/tests/a.rs"], []),
                                (["App/Sources/Pane.swift"], [("macOS app", "none")]),
                                (["Core/crates/tether-cli/skill/tether/SKILL.md"], [("macOS app", "none")]),
                                (["Core/crates/tether-cli/src/watch.rs"], [("macOS app", "none")]),
                                (["Core/crates/tether-hub/src/http.rs"], []),
                                (["Fleet/Web/src/page.tsx"], [("Swift packages", "all")]),
                                (["Packages/TetherCore/Tests/A.swift"], [("Swift packages", "all")])):
            jobs, _, _ = ci.mac_jobs("pull_request", paths)
            self.assertEqual([(job["name"], job["packages"]) for job in jobs], expected, paths)

    def test_a_merge_and_a_manual_run_check_everything(self):
        for event, fleet_part in (("push", "demo"), ("workflow_dispatch", "both")):
            jobs, sources, _ = ci.mac_jobs(event, ["docs/cli.md"])
            self.assertEqual(sources, {"*"})
            self.assertEqual([job["name"] for job in jobs],
                             ["macOS app", "Swift packages", "Release build and first start", "Fleet host"])
            self.assertEqual([job["standalone"] for job in jobs], [False, False, True, False])
            self.assertEqual([job["fleet"] for job in jobs], ["none"] * 3 + [fleet_part])

    def test_the_two_macs_test_every_package_once(self):
        every = [path.parent.name for path in Path("Packages").glob("*/Tests")]
        self.assertLessEqual(ci.BESIDE_APP, set(every))
        for packages in ([], ["TetherCore", "TetherRemote"], ["TetherNew"]):
            parts = ci.shard(packages, "beside-app") + ci.shard(packages, "others")
            self.assertCountEqual(parts, packages or every)
            self.assertEqual(ci.shard(packages, "all"), packages)
        with self.assertRaises(ValueError):
            ci.shard([], "none")

    def test_fleet_selection_preserves_workflow_paths_and_conservative_fallback(self):
        for path in ("Makefile", "Tools/panel-preview/build.sh", "Packages/TetherCore/Sources/A.swift",
                     "Core/Cargo.lock", "Core/crates/tether-fleet/tests/cli.rs", "Fleet/a",
                     "Scripts/fixtures/test_flow_simulator.py", ".github/actions/mac-build/action.yml",
                     ".github/workflows/fleet-host.yml", ".github/workflows/swift.yml"):
            self.assertTrue(fleet.host_required([path]), path)
        for path in ("README.md", "App/Sources/A.swift", "Packages/TetherCore/Tests/A.swift",
                     "Core/crates/tether-core/tests/cli.rs", "Tools/tether-middleware/index.mjs"):
            self.assertFalse(fleet.host_required([path]), path)
        self.assertTrue(fleet.host_required([]))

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
        for name in ("heavy", "fleet-priority", "live-report"):
            self.assertIn(f"Scripts/fixtures/{name}.test.mjs", fleet.MAC_NODE)
        for name in ("fleet-resources", "ios-session/probe"):
            self.assertIn(f"Scripts/fixtures/{name}.test.mjs", fleet.portable_node())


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
        app, sources, tests = ci.select(paths)
        return ["app"] * app + ["packages"] * bool(sources or tests)

    def test_linux_checks_need_no_mac(self):
        files = [".github/workflows/core.yml", ".github/actions/fleet-flow/run.sh",
                 "Tools/tether-middleware/src/index.mjs", "Scripts/fixtures/test_flow_simulator.py",
                 "Scripts/fixtures/fleet-listening.test.mjs", ".github/workflows/fleet-image.yml",
                 "Fleet/Tests/hub.mjs", "Core/crates/tether-hub/web/index.html", "Core/README.md",
                 "Tools/tether-distribution/hub/Dockerfile", "Packages/TetherRemote/Tests/Web/a.test.ts",
                 "Scripts/check-rules.mjs", "Tools/tether-preview/swiftui/hot/HotReload.swift",
                 ".github/actions/preview-pictures/action.yml"]
        self.assertEqual(self.targets(*files), [])
        self.assertEqual(self.targets(*files, "App/Sources/Pane.swift"), ["app"])
        self.assertEqual(self.targets(*files, "Packages/TetherCore/Tests/A.swift"), ["packages"])
        self.assertEqual(self.targets(*files, "Scripts/build-standalone.sh"), ["app", "packages"])

    def test_docs_and_rust_integration_tests_need_no_swift_runner(self):
        self.assertEqual(self.targets("README.md", "docs/cli.md", "Core/crates/x/tests/a.rs"), [])

    def test_test_only_does_not_spread_to_consumers(self):
        files = ["Packages/TetherCore/Tests/A.swift"]
        self.assertEqual(self.targets(*files), ["packages"])
        _, sources, tests = ci.select(files)
        self.assertEqual(ci.affected(sources, tests), ["TetherCore"])

    def test_unknown_or_missing_inputs_run_everything(self):
        for files in ([], ["Makefile"], ["Packages/Removed/Sources/A.swift"],
                      ["Packages/TetherCore/Package.swift"], ["Core/Cargo.toml"],
                      ["Core/crates/tether-new/src/lib.rs"], ["Core/crates/tether-hub/build.rs"],
                      ["Tools/new/tool.py"], [".github/workflows/swift.yml"], ["Scripts/build-core.sh"]):
            self.assertEqual(self.targets(*files), ["app", "packages"])
            self.assertEqual(ci.select(files)[1], {"*"})

    def test_source_changes_reach_indirect_consumers_even_with_test_edits(self):
        graph = {"TetherCore": set(), "TetherRemote": {"TetherCore"},
                 "TetherAgent": {"TetherRemote"}, "TetherOther": set()}
        app, sources, tests = ci.select(["Packages/TetherCore/Sources/Core.swift",
                                         "Packages/TetherRemote/Tests/A.swift"])
        self.assertTrue(app)
        with patch.object(ci, "dependencies", return_value=graph):
            self.assertEqual(ci.affected(sources, tests), ["TetherAgent", "TetherCore", "TetherRemote"])

    def test_rust_changes_reach_what_links_or_bundles_the_crate(self):
        both = {"TetherAgent", "TetherRemote"}
        for crate, app, packages in (("tether-core", True, {"TetherAgent"}), ("tether-hub-link", True, {"TetherAgent"}),
                                     ("tether-remote", True, {"TetherRemote"}),
                                     ("tether-h264-wasm", True, {"TetherRemote"}),
                                     ("uniffi-bindgen-swift", True, both),
                                     ("tether-cli", True, set()), ("tether-mcp", True, set()),
                                     ("tether-hub", False, set()), ("tether-fleet", False, set()),
                                     ("tether-android-host", False, set())):
            for file in ("src/lib.rs", "Cargo.toml"):
                self.assertEqual(ci.select([f"Core/crates/{crate}/{file}"]), (app, packages, set()), crate)

    def test_the_bundled_page_is_tested_by_the_package_that_serves_it(self):
        for path in ("Fleet/Web/page.js", "Packages/TetherRemote/Web/src/app.ts", "Packages/TetherWebShared/a.ts"):
            self.assertEqual(ci.select([path]), (False, set(), {"TetherRemote"}))

    def test_a_file_that_another_package_reads_selects_its_tests_too(self):
        self.assertEqual(ci.select(["Core/crates/tether-hub-link/src/agent.rs"]),
                         (True, {"TetherAgent"}, {"TetherCore"}))
        self.assertEqual(ci.select(["Packages/TetherRemote/Web/src/lib/themes.generated.ts"]),
                         (False, set(), {"TetherRemote", "TetherTheme"}))
        for path, package in ci.READ_BY_TESTS.items():
            self.assertTrue(Path(path).is_file(), path)
            suites = Path("Packages", package, "Tests").rglob("*.swift")
            self.assertTrue(any(Path(path).name in suite.read_text() for suite in suites), path)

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
