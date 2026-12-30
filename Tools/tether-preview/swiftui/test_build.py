"""Checks that need neither Swift nor a network."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import build
import preview


class BuildTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name).resolve()

    def write(self, name, text=""):
        path = self.folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def test_one_app_target_is_accepted(self):
        self.write("App.swift", "import SwiftUI\n@main struct A: App {}")
        self.write("Views/Row.swift")
        self.write(".build/Old.swift", "@main struct B {}")
        files = build.swift_sources(self.folder)
        self.assertEqual([str(name) for name in files], ["App.swift", "Views/Row.swift"])
        build.check_entry(files)
        self.write("Other.swift", "@main struct B: App {}")
        with self.assertRaisesRegex(ValueError, "More than one @main"):
            build.check_entry(build.swift_sources(self.folder))
        self.write("Package.swift")
        with self.assertRaisesRegex(ValueError, "manifest"):
            build.swift_sources(self.folder)

    def test_an_edit_replaces_only_the_changed_files(self):
        first, second = self.write("in/A.swift", "a"), self.write("in/B.swift", "b")
        target = self.folder / "out"
        build.sync({Path("A.swift"): first, Path("Old/B.swift"): second}, target)
        untouched = (target / "A.swift").stat().st_mtime_ns
        build.sync({Path("A.swift"): first, Path("New/B.swift"): second}, target)
        self.assertEqual((target / "A.swift").stat().st_mtime_ns, untouched)
        self.assertEqual(sorted(p.name for p in target.rglob("*.swift")), ["A.swift", "B.swift"])
        self.assertFalse((target / "Old/B.swift").exists())

    def test_page_text_cannot_leave_its_element(self):
        hostile = "</script><script>alert(1)</script><!--"
        page = build.page(hostile, "'" + hostile + "'", b"\0asm", {"manifest": hostile}, hostile).decode()
        self.assertEqual(page.count("</script>"), 4)
        self.assertNotIn("<script>alert", page.replace("<\\/script><script>alert", ""))
        self.assertNotIn("{{", page)

    def test_only_unread_sections_are_left_out(self):
        def section(kind, body):
            size = len(body)
            return bytes([kind, size & 0x7F | 0x80, size >> 7]) + body
        header, code = b"\0asm\x01\0\0\0", section(10, b"c" * 300)
        features = section(0, b"\x0ftarget_features" + b"f" * 200)
        names = section(0, b"\x04name" + b"n" * 200)
        self.assertEqual(build.strip(header + names + features + code + names), header + features + code)
        with self.assertRaisesRegex(ValueError, "cut short"):
            build.strip((header + code)[:-1])

    def test_assets_stay_inside_their_folder(self):
        self.write("assets/cabin.png", "png")
        self.write("secret.png", "no")
        variant = {"file": "cabin.png"}
        build.embed_assets({"images": {"cabin": {"variants": [variant]}}}, self.folder / "assets")
        self.assertEqual(variant["file"], "data:image/png;base64,cG5n")
        with self.assertRaisesRegex(ValueError, "outside"):
            build.embed_assets({"images": {"x": {"variants": [{"file": "../secret.png"}]}}},
                               self.folder / "assets")

    def test_traits_reach_the_packages_that_need_them(self):
        text = build.manifest(Path("/runtime"), {"CoreData": ("SwiftUIWeb", "Shadows")})
        self.assertEqual(text.count('traits: ["CoreData"]'), 2)
        self.assertNotIn("traits", build.manifest(Path("/runtime"), {}))

    def test_a_build_matches_what_tether_preview_verifies(self):
        token = build.store(self.folder, b"<html>", b"notices")
        self.assertEqual(build.store(self.folder, b"<html>", b"notices"), token)
        self.assertEqual(build.load(self.folder, token), (b"<html>", b"notices"))
        self.assertEqual(build.SANDBOX, preview.SANDBOX)
        (self.folder / token / "index.html").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "changed"):
            build.load(self.folder, token)
        with self.assertRaisesRegex(ValueError, "64-character"):
            build.load(self.folder, "../other")

    def test_npm_packages_are_locked(self):
        lock = json.loads((HERE / "package-lock.json").read_text())
        for name, item in lock["packages"].items():
            if name:
                self.assertIn("integrity", item, name)


if __name__ == "__main__":
    unittest.main()
