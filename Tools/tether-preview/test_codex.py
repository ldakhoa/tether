"""Codex distribution and startup checks. No network, user installation or compiler."""

import importlib.util
import json
import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import Mock, patch
from zipfile import ZipFile

import package_codex as package


def helper(skill, name="prepare"):
    spec = importlib.util.spec_from_file_location(name, skill / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class CodexPreviewTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.cache = self.root / "private cache"
        self.plugin = self.root / "installed"
        self.skill = self.plugin / package.SKILL
        self.source = self.root / "tether-preview"
        self.upload = self.root / "plugin.zip"
        self.files = {
            "__main__.py": (package.HERE / "preview.py").read_bytes(),
            "render.py": (package.HERE / "render.py").read_bytes(),
            "agent.py": (package.HERE / "agent.py").read_bytes(),
            "follow.py": (package.HERE / "follow.py").read_bytes(),
            "accessibility.js": (package.HERE / "accessibility.js").read_bytes(),
            "LICENSE.txt": (package.ROOT / "LICENSE").read_bytes(),
            "THIRD-PARTY-LICENSES.txt": b"Example notices",
            "portal.html": b"<style>body{}</style><script type='module'>void 0</script>",
            "preview.html": b'<script src="./assets/ui.js"></script>',
            "assets/ui.js": "const label = '🖐';".encode(),
            "assets/duo-test.bin": bytes(range(256)),
            "assets/favicon.png": b"\x89PNG\r\n",
        }

    def build(self, files):
        with ZipFile(self.source, "w") as program:
            for name, data in files.items():
                program.writestr(name, data)
            program.writestr("lakeside.html", "unused demo")
        package.package_bundled(self.source, self.upload)

    def install(self):
        self.build(self.files)
        with ZipFile(self.upload) as plugin:
            self.assertIsNone(plugin.testzip())
            for name in plugin.namelist():
                self.assertTrue(name in package.FILES or name.startswith(package.SKILL + "/"))
                if name != "assets/icon.png":
                    plugin.read(name).decode("utf-8")
            self.assertNotIn(".mcp.json", plugin.namelist())
            manifest = json.loads(plugin.read(package.MANIFEST))
            self.assertFalse({"mcpServers", "hooks", "apps"} & manifest.keys())
            self.assertIn("Preview my app in Tether.", manifest["interface"]["defaultPrompt"])
            self.assertEqual(manifest["interface"]["privacyPolicyURL"],
                             "https://github.com/ldakhoa/tether/blob/main/Tools/tether-preview/codex-plugin/PRIVACY.md")
            plugin.extractall(self.plugin)
        return helper(self.skill)

    def test_marketplace_keeps_the_native_plugin_separate(self):
        catalog = json.loads((package.ROOT / ".agents/plugins/marketplace.json").read_text())
        entries = {p["name"]: p["source"]["path"] for p in catalog["plugins"]}
        self.assertEqual(entries["tether"], "./Core/crates/tether-cli/skill")
        self.assertEqual(package.ROOT / entries["tether-preview"], package.PLUGIN)
        manifest = json.loads((package.PLUGIN / ".codex-plugin/plugin.json").read_text())
        self.assertEqual(manifest["name"], "tether-preview")
        self.assertTrue((package.PLUGIN / manifest["skills"] / "preview/SKILL.md").is_file())
        self.assertIn("Preview my app in Tether on iPhone Duo.", manifest["interface"]["defaultPrompt"])
        self.assertTrue((package.PLUGIN / manifest["interface"]["logo"]).is_file())
        self.assertEqual(manifest["interface"]["privacyPolicyURL"], "https://tethercli.space/preview/privacy.html")
        self.assertEqual(manifest["interface"]["termsOfServiceURL"], "https://tethercli.space/preview/terms.html")
        self.assertFalse({"hooks", "apps"} & manifest.keys())
        self.assertEqual(manifest["mcpServers"], "./.mcp.json")
        cases = manifest["extensions"]["com.openai"]["review"]["test_cases"]
        self.assertEqual((len(cases["positive"]), len(cases["negative"])), (5, 3))
        self.assertEqual({c["tools_triggered"] for c in cases["positive"]},
                         {"get_tether_viewports", "check_tether_layout"})

    def test_source_archive_matches_marketplace_and_excludes_runtime(self):
        package.package(self.upload)
        original = self.upload.read_bytes()
        package.package(self.upload)
        self.assertEqual(self.upload.read_bytes(), original)
        with ZipFile(self.upload) as plugin:
            self.assertIsNone(plugin.testzip())
            self.assertEqual(plugin.namelist(), sorted((*package.FILES, "LICENSE")))
            self.assertFalse(any("/assets/live/" in name for name in plugin.namelist()))
            for name in package.FILES:
                self.assertEqual(plugin.read(name), (package.PLUGIN / name).read_bytes())
            self.assertEqual(plugin.read("LICENSE"), (package.ROOT / "LICENSE").read_bytes())
            config = json.loads(plugin.read(".mcp.json"))
            self.assertEqual(config["mcpServers"], {"tether-layout": {
                "url": "https://tethercli.space/mcp", "extensions": {"com.openai": {"auth": {"type": "none"}}}}})
            hosted = plugin.read(package.SKILL + "/references/hosted.md")
            for filename in ("prepare.py", "measure.py", "profiles.json"):
                self.assertIn(("scripts/" + filename).encode(), hosted)
            plugin.extractall(self.plugin)
        setup = helper(self.skill)
        self.assertEqual(setup.REVISION,
                         json.loads((self.skill / "scripts/profiles.json").read_bytes())["revision"])

    def test_source_packaging_rejects_another_endpoint_or_revision_and_keeps_last_good_zip(self):
        package.package(self.upload)
        original = self.upload.read_bytes()
        for part in (".mcp.json", f"{package.SKILL}/scripts/profiles.json"):
            read = package.read

            def edited(folder, name):
                data = read(folder, name)
                if name != part:
                    return data
                if name == ".mcp.json":
                    return data.replace(b"tethercli.space", b"example.com")
                return json.dumps({**json.loads(data), "revision": "0" * 40}).encode()

            with patch.object(package, "read", edited), self.assertRaises(ValueError):
                package.package(self.upload)
            self.assertEqual(self.upload.read_bytes(), original)

    def test_bundled_launch_restores_the_real_resources_without_a_checkout(self):
        setup = self.install()
        with patch("subprocess.run") as fetch:
            program = setup.prepare(self.skill, self.cache)
            with ZipFile(program) as bundle:
                self.assertEqual({name: bundle.read(name) for name in bundle.namelist()}, self.files)
            with patch.object(setup, "assemble") as assemble:
                self.assertEqual(setup.prepare(self.skill, self.cache), program)
                assemble.assert_not_called()
            program.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "cached"):
                setup.prepare(self.skill, self.cache)
            fetch.assert_not_called()

    def test_incomplete_or_changed_package_stops_without_a_download(self):
        setup = self.install()
        assets = self.skill / "assets"
        with patch("subprocess.run") as fetch:
            (assets / "live/assets/ui.js").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "file changed"):
                setup.prepare(self.skill, self.cache)
            (assets / "live/assets/ui.js").write_bytes(self.files["assets/ui.js"])
            (assets / "live/assets/duo-test.bin.b64.txt").unlink()
            with self.assertRaisesRegex(ValueError, "Missing"):
                setup.prepare(self.skill, self.cache)
            (assets / "runtime.json").write_text("{}")
            with self.assertRaisesRegex(ValueError, "manifest changed"):
                setup.prepare(self.skill, self.cache)
            self.assertEqual(list(self.cache.iterdir()), [])
            fetch.assert_not_called()

    def test_failed_packaging_preserves_the_last_good_archive(self):
        self.build(self.files)
        original = self.upload.read_bytes()
        self.build(self.files)
        self.assertEqual(self.upload.read_bytes(), original)
        for files in (self.files | {"__main__.py": b"outdated"},
                      self.files | {"../extra": b"unrelated"},
                      {k: v for k, v in self.files.items() if k != "assets/ui.js"},
                      {k: v for k, v in self.files.items() if not k.endswith(".bin")}):
            with self.assertRaises(ValueError):
                self.build(files)
            self.assertEqual(self.upload.read_bytes(), original)

    def test_source_setup_checks_revision_before_checkout_or_make(self):
        setup = helper(package.PLUGIN / package.SKILL)
        self.assertTrue(callable(setup.from_github))
        self.assertRegex(setup.REVISION, r"^[a-f0-9]{40}$")
        with patch.dict(os.environ, GIT_DIR="app/.git", MAKEFILES="app.mk"), \
                patch.object(setup.subprocess, "run") as run:
            run.return_value.stdout = b"incorrect\n"
            with self.assertRaisesRegex(ValueError, "pinned"):
                setup.prepare(self.cache, cached_only=False)
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual([command[1] for command in commands], ["init", "remote", "fetch", "rev-parse"])
            self.assertEqual(commands[2][-1], setup.REVISION)
            for call in run.call_args_list:
                self.assertTrue(call.kwargs["cwd"].is_relative_to(self.cache))
                self.assertFalse({"GIT_DIR", "MAKEFILES"} & call.kwargs["env"].keys())
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_shared_cache_is_rejected_before_setup(self):
        setup = helper(package.PLUGIN / package.SKILL)
        self.cache.mkdir()
        self.cache.chmod(0o755)
        with patch.object(setup, "from_github") as fetch, self.assertRaisesRegex(ValueError, "private"):
            setup.prepare(self.cache, cached_only=False)
        fetch.assert_not_called()

    def test_cached_only_miss_never_downloads_or_writes(self):
        setup = helper(package.PLUGIN / package.SKILL)
        with patch.object(setup, "from_github") as fetch, self.assertRaisesRegex(ValueError, "XDG_CACHE_HOME"):
            setup.prepare(self.cache, cached_only=True)
        fetch.assert_not_called()
        self.assertFalse(self.cache.exists())

    def test_cache_reuse_and_damage(self):
        setup = helper(package.PLUGIN / package.SKILL)

        def create_fixture(work, program):
            with ZipFile(program, "x") as archive:
                for name, data in self.files.items():
                    archive.writestr(name, data)

        with patch.object(setup, "from_github", side_effect=create_fixture) as build:
            program = setup.prepare(self.cache, cached_only=False)
            self.assertEqual(program, setup.prepare(self.cache, cached_only=True))
            self.assertEqual(program, setup.prepare(self.cache, cached_only=False))
            program.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "changed"):
                setup.prepare(self.cache, cached_only=True)
            self.assertEqual(build.call_count, 1)

    def test_watch_installs_the_compiler_once_and_runs_the_pinned_source(self):
        setup = helper(package.PLUGIN / package.SKILL)
        program = self.cache / "tether-preview"
        folder = self.cache / "source/Tools/tether-preview/swiftui"
        folder.mkdir(parents=True)
        (folder / "build.py").write_bytes((package.HERE / "swiftui/build.py").read_bytes())
        answers = {"rev-parse": setup.REVISION, "status": ""}
        crashes = [0, 1]  # The first download of the SDK fails.

        def run(args, **_):
            return Mock(stdout=answers.get(args[1], "") if args[0] == "git" else None,
                        returncode=crashes.pop() if "-c" in args else 0)

        with patch.dict(os.environ, NODE_OPTIONS="--require app.js", PYTHONPATH="app"), \
                patch.object(setup.subprocess, "run", side_effect=run) as ran, \
                patch.object(setup.shutil, "which", return_value="swift"), patch.object(setup.os, "execve") as execve:
            for _ in range(2):
                setup.watch(program, Path("/app"), ["--runner-port", "4101", "--browser"])
            installs = [call for call in ran.call_args_list if call.args[0] == [str(folder / "setup-linux.sh")]]
            self.assertEqual(len(installs), 1)
            self.assertEqual(crashes, [])
            _, command, env = execve.call_args.args
            self.assertEqual(command[3:], [str(folder / "build.py"), "watch", "/app", "--tether", str(program),
                                           "--runner-port", "4101", "--browser"])
            self.assertFalse({"NODE_OPTIONS", "PYTHONPATH"} & env.keys())
            self.assertTrue(env["PATH"].startswith(env["TETHER_SWIFT_HOME"]))
            execve.reset_mock()
            for changed in ({"rev-parse": "0" * 40}, {"status": " M build.py"}):
                with patch.dict(answers, changed), self.assertRaisesRegex(ValueError, "source changed"):
                    setup.watch(program, Path("/app"), [])
            execve.assert_not_called()

    def test_skill_follows_edits_in_every_viewer(self):
        skill = package.PLUGIN / package.SKILL
        text = (skill / "SKILL.md").read_text()
        viewers = [line for line in text.splitlines() if line.startswith('exec python3 -I "$preview"')]
        self.assertEqual(len(viewers), 2)
        for line in viewers:
            self.assertIn(" --follow ", line)
        self.assertIn('--watch "$app"', text)
        for link in re.findall(r"\]\(((?:scripts|references)/[^)]+)\)", text):
            self.assertIn(f"{package.SKILL}/{link}", package.FILES)


reader = helper(package.PLUGIN / package.SKILL, "measure")
sample = json.loads((package.HERE / "layout-mcp/test/lakeside.json").read_bytes())


class Reader(unittest.TestCase):
    def setUp(self):
        self.device = {"id": "internal-only", "kind": "simulator", "selected": True, "state": "booted"}
        self.devices = [self.device]
        self.side = "inner"
        self.elements = {}
        self.omitted = 0
        for side, key in (("inner", "rects"), ("cover", "coverRects")):
            self.elements[side] = [
                {"role": "Button", "label": "private-" + str(i), "value": "not-to-be-sent",
                 "frame": dict(f, other="private"), "enabled": True}
                for i, f in enumerate(sample[key])]
        self.elements["cover"].reverse()

    def read(self, tool, args):
        if tool == "list_devices":
            return {"devices": self.devices}
        self.assertEqual(args["device"], "internal-only")
        if tool == "get_device_settings":
            return {"settings": {"display": {"supported": True, "value": self.side}}}
        self.assertEqual(tool, "describe_ui")
        self.assertTrue(args["interactive_only"])
        profile = reader.PROFILES["duo-" + self.side]
        return {"screen": {k: profile[k] for k in ("width", "height")}, "omitted": self.omitted,
                "root": {"children": self.elements[self.side]}}

    def fold(self):
        self.side = "cover"

    def test_numeric_only_reordered_pair(self):
        observed = reader.measure(self.read, "duo-both", threshold=44, pause=self.fold)
        self.assertEqual(observed, sample)
        self.assertNotIn("private", json.dumps(observed))

    def test_explicit_subset(self):
        observed = reader.measure(self.read, "duo-both", indices=[3, 1], pause=self.fold)
        for k in ["rects", "coverRects"]:
            self.assertEqual(observed[k], [sample[k][2], sample[k][0]])
        self.assertNotIn("minTarget", observed)

    def test_unselected_wrong_kind_ambiguous_selection_or_device_changed(self):
        originals = self.device.copy()
        for ds in [[], [dict(originals, selected=False)], [dict(originals, state="shutdown")],
                   [dict(originals, kind="device")], [originals, dict(originals, id="other")]]:
            self.devices = ds
            with self.assertRaises(reader.MeasurementError):
                reader.measure(self.read, "duo-inner")
        self.devices = [self.device]

        def change():
            self.fold()
            self.device["id"] = "other"

        with self.assertRaisesRegex(reader.MeasurementError, "simulator changed"):
            reader.measure(self.read, "duo-both", pause=change)

    def test_changed_or_ambiguous_labels_fail_without_disclosing_data(self):
        for label in ("private-1", "", "renamed"):
            self.setUp()
            self.elements["cover"][0]["label"] = label
            with self.assertRaises(reader.MeasurementError) as failure:
                reader.measure(self.read, "duo-both", pause=self.fold)
            self.assertNotIn("private-", str(failure.exception))

    def test_incomplete_or_invalid_geometry(self):
        for x in (float("nan"), True, 1e12, "not-to-be-sent"):
            self.elements["inner"][0]["frame"]["x"] = x
            with self.assertRaises(reader.MeasurementError):
                reader.measure(self.read, "duo-inner")
        self.setUp()
        self.omitted = 1
        with self.assertRaises(reader.MeasurementError):
            reader.measure(self.read, "duo-inner")
        self.omitted = 0
        with self.assertRaises(reader.MeasurementError):
            reader.measure(self.read, "duo-cover")
        for group in ([0], [1, 1], [], [5]):
            with self.assertRaises(reader.MeasurementError):
                reader.measure(self.read, "duo-inner", indices=group)
        for threshold in (-1, 0, float("nan"), 513):
            with self.assertRaises(reader.MeasurementError):
                reader.measure(self.read, "duo-inner", threshold=threshold)
        self.elements["inner"] = self.elements["inner"] * 5
        with self.assertRaises(reader.MeasurementError):
            reader.measure(self.read, "duo-inner")

    def test_reject_any_write_tool_before_launch(self):
        with patch.object(reader.subprocess, "run") as run, self.assertRaises(reader.MeasurementError):
            reader.read_tool("program", "socket", "set_device_setting", {})
        run.assert_not_called()

    def test_measurement_uses_only_an_existing_cached_runtime(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, XDG_CACHE_HOME=folder):
            with self.assertRaises(reader.subprocess.CalledProcessError) as failure:
                reader.prepared_program()
            self.assertIn("--cached-only", failure.exception.cmd)
            self.assertIn("XDG_CACHE_HOME", failure.exception.stderr)
            self.assertEqual(list(Path(folder).iterdir()), [])
