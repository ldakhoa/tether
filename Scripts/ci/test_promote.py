"""Exercise promotion against a disposable Git remote with offline release fixtures."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import nightly
import promote
import versions


BASE = {"stable": "0.9.0", "stableBuild": 19, "nightly": "0.10.0"}
IMAGE = "Tether-0.10.0-nightly.4.dmg"


def feed(tag, name, build):
    return f"""<rss xmlns:sparkle="{nightly.SPARKLE[1:-1]}"><channel><item>
      <sparkle:version>{build}</sparkle:version>
      <sparkle:shortVersionString>0.10.0</sparkle:shortVersionString>
      <enclosure url="https://github.com/example/tether/releases/download/{tag}/{name}"
                 sparkle:edSignature="example" length="3"/>
    </item></channel></rss>"""


class Promotion(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        source = Path(__file__).resolve().parents[2]
        paths = versions.render(source, BASE)
        self.plugin = next(iter(versions.render(source, BASE, plugin=True)))
        for path in [*paths, self.plugin]:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source / path, self.root / path)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(self.root)
        Path(versions.SOURCE).write_text(json.dumps(BASE))
        versions.sync(self.root, "sync")
        versions.sync(self.root, "plugin")
        self.responses = {
            "commits/main": {"sha": "head"},
            "git/ref/tags/nightly": {"object": {"sha": "head"}},
            "releases/latest": {"tag_name": "v0.9.0"},
            "releases/tags/nightly": {"draft": False, "prerelease": True,
                                      "assets": [{"name": IMAGE, "size": 3}]},
            "git/ref/tags/v0.10.0": None,
            "releases/tags/v0.10.0": None,
        }
        for mock in (patch.dict(os.environ, GITHUB_REPOSITORY="example/tether", GITHUB_OUTPUT="out",
                                GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1"),
                     patch.object(nightly, "api", lambda path, **kw: self.responses[path]),
                     patch.object(promote, "download_feed", return_value=feed("nightly", IMAGE, 4))):
            mock.start()
            self.addCleanup(mock.stop)

    def test_versions_and_deferred_plugin(self):
        before = Path("Core/Cargo.lock").read_text()
        versions.sync(self.root, "promote")
        versions.sync(self.root, "check")
        self.assertEqual(versions.read(self.root), {"stable": "0.10.0", "stableBuild": 20,
                                                    "nightly": "0.11.0"})
        after = Path("Core/Cargo.lock").read_text()
        def external(lock):
            return [pkg for pkg in lock.split("[[package]]") if "source = " in pkg]
        self.assertEqual(external(before), external(after))
        self.assertIn('name = "tether-cli"\nversion = "0.10.0"', after)
        self.assertIn("tether@0.9.0", Path(self.plugin).read_text())
        versions.sync(self.root, "plugin")
        self.assertIn("tether@0.10.0", Path(self.plugin).read_text())

    def test_invalid_version_and_drift(self):
        for target in ("0.9.0", "0.8.1", "v1", "01.0.0"):
            Path(versions.SOURCE).write_text(json.dumps(dict(BASE, nightly=target)))
            with self.assertRaises(ValueError):
                versions.sync(self.root, "sync")
        Path(versions.SOURCE).write_text(json.dumps(dict(BASE, nightly="1.0.0"), indent=2) + "\n")
        with self.assertRaisesRegex(ValueError, "Project.swift"):
            versions.sync(self.root, "promote")
        versions.sync(self.root, "sync")
        versions.sync(self.root, "promote")
        self.assertEqual(versions.read(self.root)["nightly"], "1.1.0")

    def test_stale_or_missing_candidate(self):
        for field, replacement in [
            ("commits/main", {"sha": "new"}),
            ("git/ref/tags/nightly", {"object": {"sha": "old"}}),
            ("releases/latest", {"tag_name": "v0.8.0"}),
            ("git/ref/tags/v0.10.0", {"object": {}}),
            ("releases/tags/nightly", {"draft": False, "prerelease": True, "assets": []}),
        ]:
            with patch.dict(self.responses, {field: replacement}), self.assertRaises(ValueError):
                promote.candidate("head", BASE)

    def test_promote_to_local_remote(self):
        self.exercise_release(race=False)

    def test_main_advances_after_last_check(self):
        self.exercise_release(race=True)

    def exercise_release(self, race):
        git = promote.git
        git("init", "-q", "-b", "main")
        git("config", "user.name", "Test")
        git("config", "user.email", "test@example.invalid")
        git("add", "--", *versions.sync(self.root, "check"))
        git("commit", "-qm", "Nightly")
        git("init", "-q", "--bare", "remote.git")
        git("remote", "add", "origin", str(self.root / "remote.git"))
        sha = git("rev-parse", "HEAD")
        os.environ["GITHUB_SHA"] = sha
        self.responses["commits/main"]["sha"] = sha
        self.responses["git/ref/tags/nightly"]["object"]["sha"] = sha
        for folder in ("plan", "prepare", "publish"):
            git("clone", "-q", "--local", str(self.root), folder)
            os.chdir(folder)
            git("config", "user.name", "Test")
            git("config", "user.email", "test@example.invalid")
            git("remote", "set-url", "origin", str(self.root / "remote.git"))
            if folder != "publish":
                promote.run(folder)
                if folder == "plan":
                    outputs = dict(line.split("=") for line in Path("out").read_text().splitlines())
                    os.environ.update(RELEASE_TREE=outputs["tree"], NIGHTLY_IMAGE=outputs["image"])
                os.chdir(self.root)
        out = Path("build/release")
        (out / "browser-cli").mkdir(parents=True)
        (out / "browser-cli/tether-cli-tether-0.10.0.tgz").write_bytes(b"cli")
        name = "Tether-0.10.0.dmg"
        (out / name).write_bytes(b"dmg")
        (out / "appcast.xml").write_text(feed("nightly", IMAGE, 4))
        with self.assertRaises(ValueError):
            promote.assets(out, versions.promoted(BASE))
        (out / "appcast.xml").write_text(feed("v0.10.0", name, 20))
        with patch.object(nightly, "gh") as gh:
            if race:
                git("-C", str(self.root), "commit", "--allow-empty", "-qm", "New work")
                git("-C", str(self.root), "push", "origin", "main")
                with self.assertRaises(subprocess.CalledProcessError):
                    promote.run("publish")
                gh.assert_not_called()
                self.assertEqual(git("ls-remote", "--tags", "origin"), "")
                self.assertEqual(git("ls-remote", "origin", "refs/heads/main").split()[0],
                                 git("-C", str(self.root), "rev-parse", "HEAD"))
                return
            promote.run("publish")
            self.assertEqual(gh.call_args.args[:3], ("release", "create", "v0.10.0"))
            self.assertIn("--latest", gh.call_args.args)
        self.assertEqual(git("rev-parse", "HEAD^{tree}"), outputs["tree"])
        self.assertEqual(git("rev-parse", "HEAD^"), sha)
        self.assertEqual(git("ls-remote", "--refs", "origin").count(git("rev-parse", "HEAD")), 2)


if __name__ == "__main__":
    unittest.main()
