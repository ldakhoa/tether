"""Codex distribution and startup checks. No network, user installation or compiler."""

import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import package_codex as package


def helper(skill):
    spec = importlib.util.spec_from_file_location("prepare", skill / "scripts/prepare.py")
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
            "accessibility.js": (package.HERE / "accessibility.js").read_bytes(),
            "LICENSE.txt": (package.ROOT / "LICENSE").read_bytes(),
            "THIRD-PARTY-LICENSES.txt": b"Example notices",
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
        package.package(self.source, self.upload)

    def install(self):
        self.build(self.files)
        with ZipFile(self.upload) as plugin:
            self.assertIsNone(plugin.testzip())
            for name in plugin.namelist():
                self.assertTrue(name in package.FILES or name.startswith(package.SKILL + "/"))
                if name != "assets/icon.png":
                    plugin.read(name).decode("utf-8")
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
        self.assertIn("Preview my app in Tether.", manifest["interface"]["defaultPrompt"])
        self.assertTrue((package.PLUGIN / manifest["interface"]["logo"]).is_file())
        self.assertTrue(manifest["interface"]["privacyPolicyURL"].endswith("/codex-plugin/PRIVACY.md"))
        self.assertFalse({"mcpServers", "hooks", "apps"} & manifest.keys())

    def test_bundled_launch_restores_the_real_resources_without_a_checkout(self):
        setup = self.install()
        with patch.object(setup, "from_github") as fetch:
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
        with patch.object(setup, "from_github") as fetch:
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
        self.assertIsNone(setup.BUNDLE_SHA256)
        self.assertRegex(setup.REVISION, r"^[a-f0-9]{40}$")
        with patch.dict(os.environ, GIT_DIR="app/.git", MAKEFILES="app.mk"), \
                patch.object(setup.subprocess, "run") as run:
            run.return_value.stdout = b"incorrect\n"
            with self.assertRaisesRegex(ValueError, "pinned"):
                setup.prepare(package.PLUGIN / package.SKILL, self.cache)
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual([command[1] for command in commands], ["init", "remote", "fetch", "rev-parse"])
            self.assertEqual(commands[2][-1], setup.REVISION)
            for call in run.call_args_list:
                self.assertEqual(call.kwargs["cwd"].parent, self.cache)
                self.assertFalse({"GIT_DIR", "MAKEFILES"} & call.kwargs["env"].keys())
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_shared_cache_is_rejected_before_setup(self):
        setup = helper(package.PLUGIN / package.SKILL)
        self.cache.mkdir()
        self.cache.chmod(0o755)
        with patch.object(setup, "from_github") as fetch, self.assertRaisesRegex(ValueError, "private"):
            setup.prepare(package.PLUGIN / package.SKILL, self.cache)
        fetch.assert_not_called()
