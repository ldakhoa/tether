#!/usr/bin/env python3
"""Checks Scripts/trim-cargo-cache.py and when heavy.sh runs it: run it directly, on macOS."""

import fcntl
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent
MEGABYTE = 1_000_000


class TrimCargoCache(unittest.TestCase):
    """Each test has a home folder of its own, with a made-up cache in it."""

    def setUp(self):
        self.home = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.home)
        self.cache = self.home / "Library/Caches/tether/cargo-target"
        self.cache.mkdir(parents=True)
        (self.cache / "CACHEDIR.TAG").touch()
        self.checkout = self.home / "checkout"
        self.checkout.mkdir()

    def unit(self, crate, own, needs=(), names=None, hours=0, profile="debug"):
        """A compiled crate with the fingerprint `own`, built from units with those in `needs`. It
        read a file of the checkout `names`, and was built `hours` ago."""
        unit = self.cache / profile / "build" / crate / f"{own:016x}"
        for folder in ("fingerprint", "out"):
            (unit / folder).mkdir(parents=True)
        prints = unit / "fingerprint"
        (prints / f"lib-{crate}").write_text(own.to_bytes(8, "little").hex())
        deps = [[1, "tether_other", False, need] for need in needs] + [[2, "serde", False, 9]]
        (prints / f"lib-{crate}.json").write_text(json.dumps({"rustc": 7, "deps": deps}))
        path = f"{names}/Core/crates/{crate}/src/../notes.md" if names else "src/lib.rs"
        dependencies = b"\x01\x02\x00\x00\x00" + path.encode() + b"\x00\x00\x00"
        (prints / f"dep-lib-{crate}").write_bytes(dependencies)
        (prints / "invoked.timestamp").write_text("This file has an mtime of its own.")
        (unit / "out" / f"lib{crate}.rlib").write_bytes(b"x" * MEGABYTE)
        self.age(unit, hours)
        return unit

    def state(self, name, hours, size=MEGABYTE, profile="debug"):
        state = self.cache / profile / "incremental" / name
        state.mkdir(parents=True)
        (state / "query-cache.bin").write_bytes(b"x" * size)
        self.age(state, hours)
        return state

    def age(self, folder, hours):
        then = time.time() - hours * 3600
        for path in [folder, *folder.rglob("*")]:
            os.utime(path, (then, then))

    def trim(self, *options, held="1"):
        about = {**os.environ, "TETHER_HEAVY_HELD": held, "TETHER_SHARED_TARGET": str(self.cache)}
        return subprocess.run(
            [sys.executable, "-B", SCRIPTS / "trim-cargo-cache.py", *options],
            env=about, capture_output=True, text=True, timeout=60,
        )

    def assertLeft(self, left, gone):
        self.assertEqual([path for path in left if not path.exists()], [], "went")
        self.assertEqual([path for path in gone if path.exists()], [], "stayed")

    def test_only_the_last_compilation_keeps_its_object_files(self):
        out = self.unit("tether-core", 1, names=self.checkout) / "out"
        first = [out / "core-1.one.aaa.rcgu.o", out / "core-1.two.aaa.rcgu.o"]
        last = [out / "core-1.one.bbb.rcgu.o", out / "core-1.two.bbb.rcgu.o"]
        # For these two the last compilation links every file of the one before, for hub-3 after it
        # compiled one part more. Nobody can tell the two compilations apart then, so both stay.
        same = [out / "cli-2.one.aaa.rcgu.o", out / "cli-2.one.bbb.rcgu.o"]
        more = [out / f"hub-3.{part}.rcgu.o" for part in ("one.aaa", "one.bbb", "two.bbb")]
        for file in (*first, same[0], more[0], more[2]):
            file.write_text("compiled")
        time.sleep(5.2)
        os.link(first[0], last[0])
        last[1].write_text("compiled")
        os.link(same[0], same[1])
        os.link(more[0], more[1])
        self.assertEqual(self.trim("--free", "0").returncode, 0)
        self.assertLeft([*last, *same, *more, out / "libtether-core.rlib"], first)

    def test_what_belongs_to_a_checkout_that_exists_stays(self):
        gone = self.home / "gone"
        left = [
            self.unit("tether-cli", 1, needs=[2], names=self.checkout, hours=90),
            self.unit("tether-core", 2, needs=[3], hours=90),
            self.unit("tether-reach", 3, hours=90),
            self.unit("tether-hub", 4, needs=[2], hours=90, profile="aarch64-apple-darwin/release"),
            self.unit("tether-net", 5, hours=2),
            self.unit("serde", 6, hours=90),
        ]
        removed = [
            self.unit("tether-cli", 11, needs=[12], names=gone),
            self.unit("tether-core", 12),
            self.unit("tether-net", 13, hours=4, profile="aarch64-apple-darwin/release"),
            self.state("tether_core-1", hours=0),
            self.state("tether_core-2", hours=0, profile="aarch64-apple-darwin/debug"),
        ]
        ended = self.trim("--free", "1000000", "--keep", "0")
        self.assertEqual(ended.returncode, 0, ended.stderr)
        self.assertLeft(left, removed)

    def test_nobody_has_to_compile_anything_again_when_there_is_room(self):
        gone = self.unit("tether-cli", 1, names=self.home / "gone")
        useful = [self.unit("tether-net", 2, hours=90), self.state("tether_core-1", hours=90)]
        self.trim("--free", "0", "--keep", "0")
        self.assertLeft(useful, [gone])
        self.trim("--free", "1000000", "--keep", "1000")
        self.assertLeft(useful, [])

    def test_the_oldest_goes_first_and_only_as_much_as_needed(self):
        states = [self.state(f"tether_core-{hours}", hours, 2 * MEGABYTE) for hours in (1, 3, 2)]
        self.trim("--free", "1000000", "--keep", "0.003")
        self.assertLeft(states[:1], states[1:])

    def test_a_dry_run_only_says_what_would_go(self):
        gone = self.unit("tether-cli", 1, names=self.home / "gone")
        ended = self.trim("--dry-run", "--free", "0")
        self.assertIn("1 units of checkouts that no longer exist", ended.stdout)
        self.assertLeft([gone], [self.cache / ".tether-trimmed"])

    def test_a_running_build_and_a_missing_lock_leave_everything(self):
        gone = self.unit("tether-cli", 1, names=self.home / "gone")
        self.assertNotEqual(self.trim(held="").returncode, 0)
        with open(self.cache / "debug/.cargo-build-lock", "w") as build:
            fcntl.flock(build, fcntl.LOCK_EX)
            self.assertNotEqual(self.trim().returncode, 0)
        self.assertLeft([gone], [])
        self.assertEqual(self.trim().returncode, 0)
        self.assertLeft([], [gone])

    def heavy(self, below):
        about = {name: value for name, value in os.environ.items() if name != "TETHER_HEAVY_HELD"}
        about.update(HOME=str(self.home), TETHER_HEAVY_LOCK=str(self.home / "lock"))
        about.update(TETHER_HEAVY_FREE_GB=str(below))
        return subprocess.run(
            [SCRIPTS / "heavy.sh", "echo", "done"],
            env=about, capture_output=True, text=True, timeout=60,
        )

    def test_heavy_trims_when_the_disk_is_short_and_not_twice_in_a_row(self):
        gone = self.unit("tether-cli", 1, names=self.home / "gone")
        ended = self.heavy(0)
        self.assertEqual((ended.stdout, ended.stderr), ("done\n", ""))
        self.assertLeft([gone], [])
        ended = self.heavy(1_000_000)
        self.assertEqual(ended.stdout, "done\n")
        self.assertIn("1 units of checkouts that no longer exist", ended.stderr)
        self.assertLeft([], [gone])
        gone = self.unit("tether-cli", 2, names=self.home / "gone")
        ended = self.heavy(1_000_000)
        self.assertEqual((ended.stdout, ended.stderr), ("done\n", ""))
        self.assertLeft([gone], [])
        self.age(self.cache / ".tether-trimmed", 0.2)
        self.heavy(1_000_000)
        self.assertLeft([], [gone])

    def test_heavy_runs_the_command_when_it_cannot_trim(self):
        (self.cache / "debug").mkdir()
        with open(self.cache / "debug/.cargo-lock", "w") as build:
            fcntl.flock(build, fcntl.LOCK_EX)
            ended = self.heavy(1_000_000)
        self.assertEqual((ended.returncode, ended.stdout), (0, "done\n"))
        self.assertIn("A build is using the shared Cargo cache", ended.stderr)


if __name__ == "__main__":
    unittest.main()
