"""Run from the repository root with python3 -B Scripts/ci/test_bindings.py."""

import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest

import bindings


class Bindings(unittest.TestCase):
    def setUp(self):
        source = Path.cwd()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.addCleanup(os.chdir, source)
        os.chdir(temp.name)
        self.source = source
        self.archive = Path.cwd() / "bindings.tar.gz"
        for path in bindings.required_files():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(path.name)
        for helper in bindings.HELPERS:
            helper.chmod(0o755)
        self.asset = bindings.WEB / "assets/page.js"
        self.asset.parent.mkdir()
        self.asset.write_text("page")

    def test_clean_checkout_reuses_only_verified_products(self):
        expected = bindings.fingerprint()
        Path("Core/build/other").touch()
        bindings.pack(self.archive)
        Path("consumer").mkdir()
        os.chdir("consumer")
        bindings.unpack(self.archive)
        bindings.verify(expected)
        self.assertFalse(Path("Core/build/other").exists())
        for name in ("build-core.sh", "build-remote-core.sh", "lib/rust-bindings.sh", "ci/bindings.py"):
            path = Path("Scripts", name)
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(self.source / path, path)

        def build(*args, arch="arm64"):
            return subprocess.run(["bash", *args], text=True, capture_output=True, timeout=10,
                                  env=dict(os.environ, TETHER_CI_BINDINGS=expected, TETHER_MAC_ARCH=arch))

        for args in (["Scripts/build-core.sh"], ["Scripts/build-remote-core.sh", "--native-only"],
                     ["Scripts/build-remote-core.sh", "--web-only"]):
            result = build(*args)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Using verified Release", result.stdout)
        self.assertFalse(Path("Core/target").exists())
        self.assertEqual(build("Scripts/build-core.sh", arch="x86_64").returncode, 64)
        self.assertEqual(build("Scripts/build-remote-core.sh", "--debug").returncode, 64)
        self.asset.write_text("changed")
        self.assertNotEqual(build("Scripts/build-core.sh").returncode, 0)

    def test_missing_slice_or_header_is_rejected(self):
        for path in (bindings.REMOTE_LIB / "ios-arm64-simulator/libtether_remote_ffi.a",
                     bindings.CORE_LIB / "macos-arm64/Headers/module.modulemap"):
            path.unlink()
            with self.assertRaisesRegex(ValueError, "Missing"):
                bindings.pack(self.archive)
            path.write_text(path.name)

    def test_unusable_helper_is_rejected(self):
        bindings.HELPERS[0].chmod(0o644)
        with self.assertRaisesRegex(ValueError, "Non-executable"):
            bindings.fingerprint()

    def test_renamed_assets_change_the_fingerprint(self):
        expected = bindings.fingerprint()
        self.asset.rename(self.asset.with_name("new.js"))
        with self.assertRaisesRegex(ValueError, "do not match"):
            bindings.verify(expected)

    def test_archive_cannot_replace_other_files_or_install_links(self):
        for name, kind in (("Makefile", tarfile.REGTYPE), (str(bindings.WEB / "../a"), tarfile.REGTYPE),
                           (str(self.asset), tarfile.SYMTYPE)):
            with tarfile.open(self.archive, "w:gz") as bundle:
                info = tarfile.TarInfo(name)
                info.type = kind
                bundle.addfile(info)
            with self.assertRaisesRegex(ValueError, "Unexpected archive member"):
                bindings.unpack(self.archive)


if __name__ == "__main__":
    unittest.main()
