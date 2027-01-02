"""Checks that need neither Swift nor a network."""

import base64
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import unittest
import unittest.mock
import zipfile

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
        # A package inside the app's folder has source of its own.
        self.write("Kit/Package.swift")
        self.write("Kit/Sources/Kit/Kit.swift")
        self.assertEqual(len(build.swift_sources(self.folder)), 3)
        self.write("Package.swift")
        with self.assertRaisesRegex(ValueError, "is a package"):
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
        page = build.page(hostile, "'" + hostile + "'", build.pack(b"\0asm"), {"manifest": hostile}, hostile).decode()
        self.assertEqual(page.count("</script>"), 5)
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

    def test_a_page_has_the_frameworks_that_its_source_imports(self):
        source = self.write("App.swift", "import SwiftUI\nimport Charts; import Foundation\n  @preconcurrency import MapKit\n"
                            "@_exported public import struct CoreLocation.CLLocation\nimport Dispatch\nimport MyOwn\n"
                            "// import SceneKit\nlet important = 1\n")
        needed = build.needed_frameworks({Path("App.swift"): source})
        self.assertEqual(needed, {"Charts", "MapKit", "WeatherKit", "Dispatch"})
        text = build.manifest(Path("/runtime"), {}, needed)
        self.assertIn('.product(name: "Charts", package: "SwiftUIWeb"),\n', text)
        # The compiler's own host has the real one.
        self.assertIn('.product(name: "Dispatch", package: "Shadows", condition: .when(platforms: [.wasi])),\n', text)
        self.assertNotIn("SceneKit", text)

    def test_source_is_read_as_for_an_iphone_simulator(self):
        text = ("#if os(iOS) && !os(macOS)\nlet a = 1 // os(iOS)\n#elseif targetEnvironment( simulator ) || os( iOS )\n"
                "#endif\nlet b = \"#if os(iOS)\"\n  #if !os(iOS) // é\n  #endif\n")
        read = build.read_source(self.write("App.swift", text)).decode()
        self.assertEqual([len(line) for line in read.splitlines()], [len(line) for line in text.splitlines()])
        self.assertEqual(" ".join(read.split()), " ".join(
            text.replace("#if os(iOS) &&", "#if true &&").replace("targetEnvironment( simulator ) || os( iOS )", "true || true")
            .replace("#if !os(iOS)", "#if !true").split()))

    def test_source_does_without_what_only_apple_or_a_test_has(self):
        def read(text, c_modules=frozenset()):
            read = build.read_source(self.write("App.swift", text), c_modules).decode()
            self.assertEqual(len(read.splitlines()), len(text.splitlines()))
            return " ".join(read.split())
        self.assertEqual(read("#if canImport(XCTest) && os(WASI)\n#endif"), "#if false && os(WASI) #endif")
        self.assertEqual(read("#if os(WASI)\nimport XCTest\n#endif"), "#if false import XCTest #endif")
        self.assertEqual(read("#if DEBUG && os(iOS)\nimport MachO\n#endif"), "#if false && true import MachO #endif")
        self.assertEqual(read("task.urlSession?(session, task: task)\nself.onTap?(1)"), "task.urlSession (session, task: task) self.onTap?(1)")
        self.assertEqual(read("@main\nclass AppDelegate: NSObject, UIApplicationDelegate {}"),
                         "@main final class AppDelegate: NSObject, UIApplicationDelegate {}")
        self.assertEqual(read("@objcMembers class A { @objc(go:) dynamic func go(_ a: Int) {} }"), "class A { dynamic func go(_ a: Int) {} }")
        # The header of a C module has to see the same platform, unless the file is about views.
        self.assertEqual(read("import Shims\n#if os(iOS)\n#endif", {"Shims"}), "import Shims #if os(iOS) #endif")
        self.assertEqual(read("import Shims\nimport UIKit\n#if os(iOS)\n#endif", {"Shims"}), "import Shims import UIKit #if true #endif")

    def test_an_app_keeps_its_own_name_for_a_color(self):
        self.write("App/Assets.xcassets/brand.colorset/Contents.json")
        self.write("App/Assets.xcassets/Group.xcassets/Contents.json")
        self.write("App/Model.xcdatamodeld/Model.xcdatamodel/contents")
        source = self.write("App/App.swift", "extension Color {\n    static let brand = Color(\"brand\")\n}\n"
                            "extension ShapeStyle where Self == Color {\n    static var sky: Color {\n        Color(\"sky\")\n    }\n"
                            "    static var sand: Color {\n        Color(\"sand\")\n    }\n}\n"
                            "struct Theme {\n    static let sea = 1\n}\n").parent
        tools = []

        def tool(*command):
            tools.append([Path(part).name for part in command])
            Path(command[2 if "Asset" in command[0] else 1]).write_text(
                "extension SwiftUI.Color {\n    static var brand: SwiftUI.Color { .init(brand) }\n"
                "    static var sky: SwiftUI.Color { .init(sky) }\n    static var sand: SwiftUI.Color { .init(sand) }\n"
                "    static var sea: SwiftUI.Color { .init(sea) }\n}\n")

        with unittest.mock.patch.object(build, "generator", lambda _, name: Path(name)), \
                unittest.mock.patch.object(build, "run", tool):
            files = build.swift_sources(source)
            made = build.generated_sources(Path("/runtime"), source, files, self.folder / "made")
            self.assertEqual(build.generated_sources(Path("/runtime"), source / "App.swift", files, self.folder), {})
        self.assertEqual(tools, [
            ["AssetSymbolsGen", "--extensions", "TetherAssetSymbolsGen.swift", "Assets.xcassets"],
            ["CoreDataModelGen", "TetherCoreDataModelGen.swift", "PreviewApp", "Model.xcdatamodeld"]])
        colors = made[Path("TetherAssetSymbolsGen.swift")].read_text()
        self.assertEqual(re.findall(r"static var (\w+)", colors), ["sea"])

    def test_the_runtime_is_used_with_the_patch(self):
        self.write("pinned/Sources/A.swift", "one\ntwo\n")
        patch = self.write("the.patch", "diff --git a/Sources/A.swift b/Sources/A.swift\n--- a/Sources/A.swift\n"
                           "+++ b/Sources/A.swift\n@@ -1,2 +1,2 @@\n one\n-two\n+three\n")
        with unittest.mock.patch.object(build, "RUNTIME_PATCH", patch):
            texts = build.patched_files(self.folder / "pinned")
        self.assertEqual(texts, {"Sources/A.swift": "one\nthree\n"})
        copy = self.write("copy/Sources/A.swift", "one\ntwo\n").parents[1]
        build.copy_runtime(self.folder / "pinned", copy, texts)
        written = (copy / "Sources/A.swift").stat().st_mtime_ns
        build.copy_runtime(self.folder / "pinned", copy, texts)
        self.assertEqual((copy / "Sources/A.swift").read_text(), "one\nthree\n")
        self.assertEqual((copy / "Sources/A.swift").stat().st_mtime_ns, written)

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

    def test_an_export_holds_the_page_and_the_verified_build(self):
        os.environ["TETHER_SWIFTUI_CACHE"] = str(self.folder)
        self.addCleanup(os.environ.pop, "TETHER_SWIFTUI_CACHE")
        token = build.store(self.folder / "builds", b"<html>", b"notices")
        with zipfile.ZipFile(self.folder / "tether", "w") as bundle:
            for name, text in {"preview.html": "<title>T</title><script src=x></script>", "assets/a.js": "1",
                               "assets/duo-a.bin": "shells",
                               "assets/../../up.js": "no", "__main__.py": "no"}.items():
                bundle.writestr(name, text)
        out = self.folder / "out"
        files = build.load(self.folder / "builds", token)
        build.export(*files, out, "</script>Stay", "iphone-duo", self.folder / "tether")
        self.assertEqual(sorted(str(p.relative_to(out)) for p in out.rglob("*") if p.is_file()),
                         ["app.html", "assets/a.js", "assets/duo-a.bin.b64.txt", "index.html", "licenses.txt"])
        self.assertEqual(base64.b64decode((out / "assets/duo-a.bin.b64.txt").read_text()), b"shells")
        page = (out / "index.html").read_text()
        self.assertEqual(page.count("</script>"), 3)
        self.assertLess(page.index(token), page.index("src=x"))
        with self.assertRaisesRegex(ValueError, "already exists"):
            build.export(*files, out, "Stay", "ipad", self.folder / "tether")


if __name__ == "__main__":
    unittest.main()
