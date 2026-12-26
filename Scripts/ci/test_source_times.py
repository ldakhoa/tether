"""Run from the repository root with python3 -B Scripts/ci/test_source_times.py."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import source_times


class SourceTimes(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(temp.name)
        self.git("init", "-q")
        source_times.RECORD.parent.mkdir(parents=True)
        Path("same.rs").write_text("same")
        Path("changed.rs").write_text("before")
        self.commit("same.rs", "changed.rs")

    def git(self, *arguments):
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com", *arguments], check=True)

    def commit(self, *paths):
        self.git("add", *paths)
        self.git("commit", "-q", "--no-gpg-sign", "-m", "files")

    def old(self):
        return {path.name for path in Path(".").glob("*.rs") if path.stat().st_mtime == source_times.OLD}

    def test_only_files_the_cached_build_saw_become_old(self):
        source_times.record()
        Path("changed.rs").write_text("after")
        Path("new.rs").write_text("same")
        self.commit("changed.rs", "new.rs")
        source_times.restore()
        self.assertEqual(self.old(), {"same.rs"})

    def test_without_a_usable_record_every_file_stays_new(self):
        source_times.restore()
        source_times.RECORD.write_text("{")
        source_times.restore()
        self.assertEqual(self.old(), set())


if __name__ == "__main__":
    unittest.main()
