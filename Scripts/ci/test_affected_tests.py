"""Run from the repository root with python3 -B Scripts/ci/test_affected_tests.py."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import affected_tests as ci

SCRIPT = Path(ci.__file__).resolve()
FILES = {
    "Core/crates/wire/src/lib.rs": 'const REFUSED: [&str; 2] = ["..", "../../docs"];',
    "Core/crates/wire/tests/alone.rs": "",
    "Core/crates/wire/src/text.rs": 'const TEXT: &str = include_str!(\n    "../../../../docs/shipped.md"\n);',
    "Core/crates/hub/src/lib.rs":
        '#[cfg(test)]\nmod tests {\n    const GUIDE: &str = include_str!("../../../../docs/hub.md");\n}',
    "Core/crates/hub/src/page.css": "",
    "Core/crates/hub/tests/api.rs":
        '#[cfg(unix)]\n#[path = "support/other.rs"]\n#[allow(dead_code)]\npub(crate) mod support;\nmod lease;',
    "Core/crates/hub/tests/lease/mod.rs": "mod turns;",
    "Core/crates/hub/tests/lease/turns.rs": "",
    "Core/crates/hub/tests/support/other.rs": "",
    "Core/crates/hub/tests/fixture.json": "",
    "Core/crates/hub/tests/fast.rs": "",
    "Core/crates/hub/tests/guides.rs": 'Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")',
    "Core/crates/cli/Cargo.toml": '[package]\nname = "cli"\n\n[[bin]]\nname = "the-tool"\n\n[dependencies]\n',
    "Core/crates/cli/src/main.rs": "",
    "Core/crates/cli/tests/two-hosts.rs": "",
    "Core/crates/cli/tests/node.rs":
        'Path::new(env!("CARGO_MANIFEST_DIR"))\n    .join("../../../Scripts/fixtures/two-hosts.mjs")',
    "Core/crates/cli/tests/shared.rs": '#[path = "../../hub/tests/support/other.rs"]\nmod support;',
    "Core/crates/cli/tests/sources.rs": 'Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()',
}
GRAPH = {"wire": set(), "hub": {"wire"}, "cli": set()}
CRATE = 'env!("CARGO_MANIFEST_DIR")'


class AffectedTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        for name, text in FILES.items():
            Path(name).parent.mkdir(parents=True, exist_ok=True)
            Path(name).write_text(text)

    def chosen(self, *files):
        return {crate: names for crate, names in ci.select(list(files), GRAPH).items() if names}

    def test_a_crate_runs_its_tests_and_those_of_its_dependents(self):
        everything = ["api", "fast", "guides", "unit"]
        self.assertEqual(self.chosen("Core/crates/wire/src/lib.rs"),
                         {"wire": ["alone", "unit"], "hub": everything, "cli": ["sources"]})
        self.assertEqual(self.chosen("Core/crates/hub/src/page.css"), {"hub": everything, "cli": ["sources"]})

    def test_a_file_below_tests_runs_the_programs_it_is_part_of(self):
        self.assertEqual(self.chosen("Core/crates/hub/tests/lease/turns.rs"),
                         {"hub": ["api", "guides"], "cli": ["sources"]})
        self.assertEqual(self.chosen("Core/crates/hub/tests/support/other.rs"),
                         {"hub": ["api", "guides"], "cli": ["shared", "sources"]})
        for name in ("fixture.json", "removed.rs"):
            self.assertEqual(self.chosen(f"Core/crates/hub/tests/{name}")["hub"], ["api", "fast", "guides", "unit"])

    def test_a_file_outside_core_runs_what_reads_it(self):
        self.assertEqual(self.chosen("docs/hub.md"), {"hub": ["guides", "unit"], "cli": ["sources"]})
        self.assertEqual(self.chosen("docs/other.md"), {"hub": ["guides"], "cli": ["sources"]})
        # A file that the library contains is a part of it.
        self.assertEqual(self.chosen("docs/shipped.md"), self.chosen("Core/crates/wire/src/lib.rs"))
        # The program may import any other one.
        self.assertEqual(self.chosen("Scripts/fixtures/driver.mjs")["cli"], ["node", "sources"])

    def test_each_way_to_write_a_path_outside_the_crate_is_seen(self):
        test = Path("Core/crates/wire/tests/reader.rs")
        for text in (f'Path::new({CRATE}).join("../../../docs/hub.md")',
                     f'Path::new({CRATE}).join("..").join("..")\n    .join("..")',
                     f'format!("{{}}/../../../docs/hub.md", {CRATE})',
                     f'let root = {CRATE};\nformat!("{{root}}/../../../docs/hub.md")',
                     f'concat!({CRATE}, "/../../../docs/hub.md")',
                     f'let here = Path::new({CRATE});\nlet root = here.ancestors().nth(3);'):
            test.write_text(text)
            self.assertIn("reader", self.chosen("docs/hub.md").get("wire", []), text)

    def test_every_form_of_a_file_in_the_library_reaches_its_dependents(self):
        library = Path("Core/crates/wire/src/text.rs")
        for text in (f'include_str!(concat!({CRATE}, "/../../../docs/shipped.md"))',
                     'include!("../../../../docs/shipped.md");'):
            library.write_text(text)
            self.assertEqual(self.chosen("docs/shipped.md")["hub"], ["api", "fast", "guides", "unit"], text)

    def test_a_program_with_an_unknown_module_has_every_file_below_tests(self):
        Path("Core/crates/hub/tests/fast.rs").write_text("macro_made!();\nmod elsewhere;")
        self.assertIn("fast", self.chosen("Core/crates/hub/tests/lease/turns.rs")["hub"])

    def test_shared_inputs_and_unknown_crates_run_everything(self):
        for path in ("Core/Cargo.lock", "Core/.cargo/config.toml", ".cargo/config.toml",
                     "Core/crates/wire/Cargo.toml",
                     "Core/crates/gone/src/lib.rs", "rust-toolchain.toml", "Scripts/check.sh",
                     "Scripts/ci/affected_tests.py", ".github/workflows/core.yml"):
            self.assertIsNone(ci.select(["docs/hub.md", path], GRAPH), path)
        self.assertIsNone(ci.select([], GRAPH))

    def test_a_failure_to_tell_runs_everything_and_says_so(self):
        with patch.object(ci, "changed_files", return_value=["docs/hub.md"]), patch.object(
            ci, "workspace", side_effect=subprocess.CalledProcessError(1, "cargo")
        ), patch("builtins.print") as output:
            ci.plan()
        self.assertIn("::warning::", output.call_args_list[0].args[0])
        self.assertEqual(output.call_args.args[0], "null")

    def test_only_a_known_test_program_is_skipped(self):
        chosen = {"cli": ["node"], "wire": []}
        name = "/target/debug/deps/{}-0123456789abcdef"
        self.assertFalse(ci.skipped(chosen, "cli", name.format("node")))
        self.assertTrue(ci.skipped(chosen, "cli", name.format("shared")))
        self.assertTrue(ci.skipped(chosen, "cli", name.format("cli")))  # its unit tests
        self.assertTrue(ci.skipped(chosen, "cli", name.format("the_tool")))
        self.assertFalse(ci.skipped(chosen, "cli", name.format("unheard_of")))
        self.assertFalse(ci.skipped(chosen, "wire", "/tmp/rustdoctest/rust_out"))
        self.assertFalse(ci.skipped(chosen, "new", name.format("new")))
        self.assertFalse(ci.skipped(None, "cli", name.format("shared")))
        # Cargo writes a hyphen as an underscore.
        self.assertEqual(self.chosen("Core/crates/cli/tests/two-hosts.rs")["cli"], ["sources", "two_hosts"])
        self.assertTrue(ci.skipped(chosen, "cli", name.format("two_hosts")))
        self.assertFalse(ci.skipped({"cli": ["two_hosts"]}, "cli", name.format("two_hosts")))


class Runner(unittest.TestCase):
    def test_a_test_that_runs_keeps_its_folder_arguments_and_exit_status(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder, "hub-0123456789abcdef")
            program.write_text('#!/bin/sh\npwd\necho "$@"\nexit 7\n')
            program.chmod(0o755)
            plan = Path(folder, "plan.json")
            for chosen, status in (({"tether-hub": ["hub"]}, 7), ({"tether-hub": []}, 0), (None, 7)):
                plan.write_text(json.dumps(chosen))
                result = subprocess.run(
                    [sys.executable, "-B", SCRIPT, "run", program, "--quiet"], cwd=folder, text=True,
                    capture_output=True, env=dict(os.environ, TETHER_TEST_PLAN=str(plan), CARGO_PKG_NAME="tether-hub"))
                self.assertEqual(result.returncode, status, result.stderr)
                lines = result.stdout.splitlines()
                if status:
                    self.assertEqual([os.path.realpath(lines[0]), lines[1]], [os.path.realpath(folder), "--quiet"])
                else:
                    self.assertIn("does not reach", lines[0])


class Repository(unittest.TestCase):
    """The real tests that read files from outside their crate."""

    def test_guides_fixtures_and_sources_reach_their_readers(self):
        graph = {path.parent.name: set() for path in Path("Core/crates").glob("*/Cargo.toml")}
        for path, crate, program in (
            ("docs/fleet-api.md", "tether-hub", "api_contract"),
            ("docs/devices.md", "tether-hub", "platforms_guide"),
            ("Packages/TetherCore/Sources/TetherCore/DeviceOffer.swift", "tether-device-agent", "unit"),
            ("Packages/TetherCore/Sources/TetherCore/Tether.swift", "tether-cli", "unit"),
            ("Core/crates/tether-cli/skill/tether/SKILL.md", "tether-fleet-client", "unit"),
            ("Core/crates/tether-android-host/src/lib.rs", "tether-fleet", "cli"),
            ("Scripts/fixtures/fleet-client-contracts.json", "tether-fleet-client", "unit"),
            ("Fleet/Client/fleet.ts", "tether-fleet", "real_hub"),
            ("Project.swift", "tether-update", "unit"),
        ):
            self.assertIn(program, ci.select([path], graph)[crate], path)
        self.assertNotIn("library", ci.select(["docs/devices.md"], graph)["tether-hub"])


if __name__ == "__main__":
    unittest.main()
