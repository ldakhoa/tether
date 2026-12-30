"""Replay the nightly workflow with local files and no GitHub writes."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import nightly


SHA = "a" * 40
REPO = "example/tether"
DMG = "Tether-0.10.0-nightly.4.dmg"


class Nightly(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        folder = Path(temp.name)
        self.output = folder / "output"
        self.feed = folder / "appcast.xml"
        self.feed.write_text(f"""<rss xmlns:sparkle="{nightly.SPARKLE[1:-1]}"><channel><item>
          <sparkle:version>4</sparkle:version>
          <sparkle:shortVersionString>0.10.0</sparkle:shortVersionString>
          <enclosure url="https://github.com/{REPO}/releases/download/nightly/{DMG}"
                     sparkle:edSignature="example" length="3"/>
        </item></channel></rss>""")
        (folder / DMG).write_bytes(b"dmg")
        self.assets = [{"name": "appcast.xml"}, {"name": "other.txt"},
                       {"name": "Tether-0.10.0-nightly.2.dmg"},
                       {"name": "Tether-0.10.0-nightly.3.dmg"}]
        self.release = dict(prerelease=True, draft=False, assets=self.assets)
        self.responses = {
            f"compare/{SHA}...main": {"status": "identical"},
            "releases/tags/nightly": self.release,
            "git/ref/tags/nightly": None,
            f"compare/nightly...{SHA}": {"status": "ahead"},
        }
        self.old_feed = self.feed.read_text().replace(DMG, self.assets[2]["name"])
        self.calls = []
        for mock in (patch.dict(os.environ, GITHUB_REPOSITORY=REPO, GITHUB_OUTPUT=str(self.output)),
                     patch.object(nightly, "OUTPUT", folder),
                     patch.object(nightly, "api", lambda path, **kw: self.responses[path]),
                     patch.object(nightly, "gh", self.record)):
            mock.start()
            self.addCleanup(mock.stop)

    def record(self, *args):
        self.calls.append(args)
        if args[:2] == ("release", "download"):
            (Path(args[-1]) / "appcast.xml").write_text(self.old_feed)

    def test_first_nightly_never_claims_latest(self):
        self.responses["releases/tags/nightly"] = None
        nightly.plan(SHA)
        self.assertEqual(self.output.read_text(), "build=2\n")
        nightly.publish(SHA, "4")
        create, = self.calls
        self.assertEqual(create[:3], ("release", "create", "nightly"))
        self.assertIn("--prerelease", create)
        self.assertIn("--latest=false", create)
        self.assertIn(SHA, create)

    def test_unchanged_and_stale_runs_never_build_or_publish(self):
        for status in ("identical", "behind"):
            self.responses[f"compare/nightly...{SHA}"]["status"] = status
            nightly.plan(SHA)
            nightly.publish(SHA, "4")
        self.assertFalse(self.output.exists())
        self.assertEqual(self.calls, [])

    def test_publish_the_built_commit_when_main_moves_on(self):
        self.responses[f"compare/{SHA}...main"]["status"] = "ahead"
        nightly.plan(SHA)
        self.assertEqual(self.output.read_text(), "build=4\n")
        nightly.publish(SHA, "4")
        self.assertIn(f"sha={SHA}", self.calls[3])

    def test_refuse_a_commit_that_is_not_on_main(self):
        for status in ("behind", "diverged"):
            self.responses[f"compare/{SHA}...main"]["status"] = status
            with self.assertRaises(RuntimeError):
                nightly.plan(SHA)
            with self.assertRaises(RuntimeError):
                nightly.publish(SHA, "4")
        self.assertFalse(self.output.exists())
        self.assertFalse(self.calls)

    def test_publish_then_advance_tag_and_retain_previous_image(self):
        nightly.plan(SHA)
        self.assertEqual(self.output.read_text(), "build=4\n")
        nightly.publish(SHA, "4")
        backup, upload, switch, tag, prune = self.calls
        self.assertEqual(upload, ("release", "upload", "nightly", self.feed.parent / DMG))
        self.assertEqual(backup[:3], ("release", "download", "nightly"))
        self.assertEqual(switch, ("release", "upload", "nightly", self.feed, "--clobber"))
        self.assertIn(f"repos/{REPO}/git/refs/tags/nightly", tag)
        self.assertIn(f"sha={SHA}", tag)
        self.assertEqual(prune, ("release", "delete-asset", "nightly", self.assets[3]["name"], "--yes"))

    def test_failure_restores_feed_and_allows_retry(self):
        def fail(*args):
            self.record(*args)
            if args[:2] == ("release", "upload") and args[3] == self.feed:
                raise subprocess.CalledProcessError(1, "gh")
            if args[-1] == "--clobber":
                self.assertEqual(args[3].read_text(), self.old_feed)

        with patch.object(nightly, "gh", fail), self.assertRaises(subprocess.CalledProcessError):
            nightly.publish(SHA, "4")
        self.assertEqual(self.calls[-1][-1], "--clobber")
        self.assertFalse(any(args[0] == "api" for args in self.calls))
        self.assets.append({"name": DMG})
        nightly.plan(SHA)
        self.assertEqual(self.output.read_text(), "build=5\n")

    def test_refuse_downgrades_or_non_nightly_feed(self):
        with self.assertRaises(ValueError):
            nightly.publish(SHA, "5")
        self.feed.write_text(self.feed.read_text().replace("download/nightly", "latest/download"))
        with self.assertRaises(ValueError):
            nightly.publish(SHA, "4")
        self.assertFalse(self.calls)

    def test_missing_release_with_existing_tag_is_not_a_first_run(self):
        self.responses["releases/tags/nightly"] = None
        self.responses["git/ref/tags/nightly"] = {"ref": "refs/tags/nightly"}
        with self.assertRaises(RuntimeError):
            nightly.plan(SHA)
        self.assertFalse(self.output.exists())

    def test_existing_empty_prerelease_is_updated_in_place(self):
        self.assets.clear()
        nightly.publish(SHA, "4")
        self.assertEqual(self.calls[0][:3], ("release", "upload", "nightly"))
        self.assertEqual(self.calls[-1][0], "api")

    def test_refuse_stable_or_diverged_history(self):
        self.release["prerelease"] = False
        with self.assertRaises(RuntimeError):
            nightly.plan(SHA)
        self.release["prerelease"] = True
        self.responses[f"compare/nightly...{SHA}"]["status"] = "diverged"
        with self.assertRaises(RuntimeError):
            nightly.publish(SHA, "4")
        self.assertFalse(self.calls)


if __name__ == "__main__":
    unittest.main()
