"""How an app's Swift packages are found and read. Needs neither Swift nor a network."""

import contextlib
import io
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import unittest
import unittest.mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build
import packages
from hot import engine, library, plan

PROJECT = """// !$*UTF8*$!
{
    archiveVersion = 1;
    objects = {
        ROOT /* Project */ = {isa = PBXProject; mainGroup = MAIN; projectDirPath = ""; targets = (APP, WIDGET, ); };
        MAIN = {isa = PBXGroup; children = (FOLDER, OTHER, SYNCED, ); sourceTree = "<group>"; };
        FOLDER = {isa = PBXGroup; children = (ONE, TWO, ); path = App; sourceTree = "<group>"; };
        OTHER = {isa = PBXGroup; children = (SHARED, ); path = "The Widget"; sourceTree = "<group>"; };
        SYNCED = {isa = PBXFileSystemSynchronizedRootGroup; exceptions = (SET, ); path = Kit; sourceTree = SOURCE_ROOT; };
        SET = {isa = PBXFileSystemSynchronizedBuildFileExceptionSet; membershipExceptions = (Model.swift, ); target = APP; };
        ONE /* App.swift */ = {isa = PBXFileReference; path = App.swift; sourceTree = "<group>"; };
        TWO = {isa = PBXFileReference; path = Widget.swift; sourceTree = "<group>"; };
        SHARED = {isa = PBXFileReference; path = Shared.swift; sourceTree = "<group>"; };
        F1 = {isa = PBXBuildFile; fileRef = ONE; }; F2 = {isa = PBXBuildFile; fileRef = TWO; };
        F3 = {isa = PBXBuildFile; fileRef = SHARED; }; F4 = {isa = PBXBuildFile; productRef = P1; };
        S1 = {isa = PBXSourcesBuildPhase; files = (F1, F3, ); }; S2 = {isa = PBXSourcesBuildPhase; files = (F2, F3, ); };
        APP = {isa = PBXNativeTarget; buildPhases = (S1, ); productType = "com.apple.product-type.application"; };
        WIDGET = {isa = PBXNativeTarget; buildPhases = (S2, ); fileSystemSynchronizedGroups = (SYNCED, );
            productType = "com.apple.product-type.app-extension"; };
        R1 = {isa = XCRemoteSwiftPackageReference; repositoryURL = "https://example.com/some/swift-Lines.git";
            requirement = {kind = upToNextMajorVersion; minimumVersion = 1.2.0; }; };
        R2 = {isa = XCRemoteSwiftPackageReference; repositoryURL = "https://example.com/some/lint";
            requirement = {kind = branch; branch = "main \\"x\\""; }; };
        P1 = {isa = XCSwiftPackageProductDependency; package = R1; productName = Lines; };
        P2 = {isa = XCSwiftPackageProductDependency; package = R2; productName = "plugin:Lint"; };
    };
    rootObject = ROOT;
}
"""


def manifest(name, targets, dependencies=(), products=None):
    """What SwiftPM says about a package. A target is its name, or a dictionary."""
    targets = [dict({"type": "regular", "dependencies": [], "settings": []}, **(item if isinstance(item, dict) else {"name": item}))
               for item in targets]
    products = products or {item["name"]: [item["name"]] for item in targets if item["type"] != "test"}
    return dict(name=name, targets=targets, dependencies=list(dependencies),
                products=[dict(name=product, targets=names) for product, names in products.items()])


def remote(name, least, most):
    return {"sourceControl": [{"identity": name, "location": {"remote": [{"urlString": f"https://example.com/{name}"}]},
                               "requirement": {"range": [{"lowerBound": least, "upperBound": most}]}}]}


class PackageTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name).resolve()
        (self.folder / "repo/.git").mkdir(parents=True)
        self.manifests, self.fetched = {}, []

    def write(self, name, text=""):
        path = self.folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def package(self, place, made, files):
        """A package on this computer. Its files are {name: text}."""
        self.write(f"{place}/Package.swift", " ".join(f'"{target["name"]}"' for target in made["targets"]))
        for name, text in files.items():
            self.write(f"{place}/{name}", text)
        self.manifests[self.folder / place] = made

    def read(self, source):
        source = self.folder / source

        def fetch(found):
            self.fetched.append({package: found.rules[package] for _, package in found.products})
            for folder in self.manifests:
                if "checkouts" in folder.parts:
                    found.remote[folder.name] = packages.Package(folder, False)

        with unittest.mock.patch.object(packages, "describe", self.manifests.__getitem__), \
                unittest.mock.patch.object(packages.Packages, "fetch", fetch):
            return packages.Packages(source, build.swift_sources(source))

    def test_xcodes_project_names_packages_and_files(self):
        self.write("repo/App.xcodeproj/project.pbxproj", PROJECT)
        for name in ("App/App.swift", "App/Widget.swift", "App/New.swift", "The Widget/Shared.swift", "Kit/Model.swift", "Kit/Row.swift"):
            self.write("repo/" + name)
        project = packages.Project(self.folder / "repo/App")
        self.assertEqual(project.linked, {"Lines": "swift-lines"})
        self.assertEqual(project.remote, {
            "swift-lines": '.package(url: "https://example.com/some/swift-Lines.git", from: "1.2.0")',
            "lint": '.package(url: "https://example.com/some/lint", branch: "main \\"x\\"")'})
        # Only the widget has one file in the app's folder, and nobody was told of the new one yet.
        files = project.files(build.swift_sources(self.folder / "repo/App"))
        self.assertEqual(sorted(map(str, files)), ["App.swift", "New.swift", "outside/Kit/Model.swift", "outside/The Widget/Shared.swift"])
        self.assertEqual(packages.property_list("{ a = (b, \"c d\", ); /* e */ f = {g = h; }; }"), {"a": ["b", "c d"], "f": {"g": "h"}})
        with self.assertRaisesRegex(ValueError, "cut short"):
            packages.property_list("{ a = (b, ")

    def test_an_app_gets_what_it_imports_and_what_that_needs(self):
        self.write("repo/App.xcodeproj/project.pbxproj", PROJECT)
        self.write("repo/App/App.swift", "import SwiftUI\nimport Lines\nimport Screens\nimport Charts\n")
        inner = dict(name="Tools", dependencies=[{"target": ["Base", None]}, {"product": ["Dots", "Dots", None, {"platformNames": ["ios"]}]},
                                                 {"byName": ["Mac", {"platformNames": ["macos"]}]}])
        self.package("repo/Packages/Parts", manifest("Parts", ["Base", inner, dict(name="PartsTests", type="test"), "Unused"], [
            remote("dots", "2.0.0", "3.0.0")]), {"Sources/Base/A.swift": "", "Sources/Tools/B.swift": "", "Sources/Mac/C.swift": ""})
        screens = dict(name="Screens", path="Code", exclude=["Old"], dependencies=[{"product": ["Tools", "Parts", None, None]}], settings=[
            dict(tool="swift", kind=dict(define=dict(_0="NEW"))), dict(tool="swift", kind=dict(enableUpcomingFeature=dict(_0="ExistentialAny"))),
            dict(tool="linker", kind=dict(linkedFramework=dict(_0="UIKit"))),
            dict(tool="swift", kind=dict(define=dict(_0="MAC")), condition=dict(platformNames=["macos"]))])
        self.package("repo/App/Screens", manifest("Screens", [screens], [
            {"fileSystem": [dict(identity="parts", path=str(self.folder / "repo/Packages/Parts"))]}]),
            {"Code/Home.swift": "", "Code/Old/Home.swift": ""})
        self.package("checkouts/dots", manifest("Dots", ["Dots", "DotsCore"], products={"Dots": ["DotsCore"]}), {"Sources/DotsCore/D.swift": ""})
        self.package("checkouts/swift-lines", manifest("Lines", ["Lines"]), {"Source/Lines/L.swift": ""})
        found = self.read("repo/App")
        self.assertEqual([module.name for module in found.modules], ["Lines", "Base", "DotsCore", "Tools", "Screens"])
        self.assertEqual(list(found.files), [Path("App.swift")])
        # Versions come from Xcode's project and from the manifest of the package that asks.
        self.assertEqual(self.fetched[-1]["dots"], '.package(url: "https://example.com/dots", "2.0.0"..<"3.0.0")')
        self.assertEqual(set(self.fetched[-1]), {"swift-lines", "dots"})
        made = found.modules[-1]
        self.assertEqual((made.needs, made.settings, [str(name) for name in made.files], made.local),
                         (["Tools"], [("define", "SWIFT_PACKAGE"), ("define", "NEW")], ["Home.swift"], True))
        self.assertEqual(found.modules[3].needs, ["Base", "DotsCore"])
        self.assertEqual(found.folders(), [self.folder / "repo/App/Screens", self.folder / "repo/Packages/Parts"])

    def test_an_app_without_a_project_has_the_packages_of_the_manifest_around_it(self):
        self.write("repo/Sources/App/App.swift", "import Theme\nimport Dots\n")
        self.package("repo", manifest("Mine", [dict(name="App", type="executable", dependencies=[
            {"byName": ["Theme", None]}, {"product": ["Dots", "dots", None, None]}]), "Theme"], [remote("dots", "1.0.0", "2.0.0")]),
            {"Sources/Theme/Theme.swift": ""})
        self.package("checkouts/dots", manifest("Dots", ["Dots"]), {"Sources/Dots/D.swift": ""})
        self.assertEqual([module.name for module in self.read("repo/Sources/App").modules], ["Theme", "Dots"])

    def test_what_cannot_be_compiled_is_named_once_it_is_missed(self):
        self.write("repo/App.xcodeproj/project.pbxproj", PROJECT)
        self.write("repo/App/App.swift", "import Lines\n")
        self.package("checkouts/swift-lines", manifest("Lines", [dict(name="Lines", dependencies=[
            {"target": ["Shapes", None]}, {"target": ["Macros", None]}, {"target": ["Old", None]}]),
            dict(name="Shapes", type="binary"), dict(name="Macros", type="macro"), "Old"]),
            {"Sources/Lines/L.swift": "", "Sources/Old/O.m": ""})
        found = self.read("repo/App")
        self.assertEqual([module.name for module in found.modules], ["Lines"])
        self.assertEqual(found.why("App.swift:1:8: error: no such module 'Shapes'\n1 | import"),
                         "\nswift-lines is only published as a compiled binary, which a preview cannot use.")
        self.assertEqual(found.why("App.swift:1:8: error: no such module 'Other'"), "")
        self.assertIn("Objective-C", found.problems["Old"])
        self.assertIn("macro", found.problems["Macros"])

    def test_a_target_has_linked_folders_and_not_its_documentation(self):
        for name in ("Shared/Test.swift", "Lines/Line.swift", "Lines/Lines.docc/Step-1.swift", "Lines/Old/Line.swift"):
            self.write(name)
        (self.folder / "Lines/Link").symlink_to("../Shared")
        (self.folder / "Shared/Loop").symlink_to("../Shared")
        found, chosen = packages.files_in(self.folder / "Lines", {"exclude": ["Old"]})
        self.assertEqual(sorted(map(str, chosen)), ["Line.swift", "Link/Test.swift"])

    def test_files_keep_the_names_that_xcode_gives_them(self):
        for name in ("Data/places.json", "en.lproj/Localizable.strings", "Info.plist", "Assets.xcassets/a.json", "App.swift",
                     "Parts/Package.swift", "Parts/own.json"):
            self.write("repo/App/" + name)
        self.write("repo/Kit/Resources/Deep/list.json")
        self.write("repo/Kit/Shapes/one.svg")
        self.write("repo/Kit/Words.xcstrings")
        self.assertEqual(sorted(packages.resources(self.folder / "repo/App")), ["en.lproj/Localizable.strings", "places.json"])
        target = dict(resources=[dict(path="Resources", rule=dict(process={})), dict(path="Shapes", rule=dict(copy={}))])
        self.assertEqual(sorted(packages.resources(self.folder / "repo/Kit", target)), ["Shapes/one.svg", "Words.xcstrings", "list.json"])
        with unittest.mock.patch.object(packages, "RESOURCE_LIMIT", 0), contextlib.redirect_stderr(io.StringIO()) as said:
            self.write("repo/App/Data/places.json", "1")
            self.assertEqual(sorted(packages.resources(self.folder / "repo/App")), ["en.lproj/Localizable.strings"])
        self.assertIn("places.json is left out", said.getvalue())

    def test_an_app_and_its_packages_share_one_table_of_strings(self):
        one, two = self.write("a", '"Home" = "Start";'), self.write("b", '"Home" = "Home";\n"Row" = "Line";')
        # The last of two counts.
        self.assertEqual(packages.content("en.lproj/Localizable.strings", [one, two]), b'"Home" = "Home";\n"Row" = "Line";\n"Home" = "Start";')
        one.write_text('{"sourceLanguage": "en", "strings": {"Home": 1}}')
        two.write_text('{"sourceLanguage": "de", "strings": {"Home": 2, "Row": 3}}')
        self.assertEqual(json.loads(packages.content("Localizable.xcstrings", [one, two])),
                         {"sourceLanguage": "en", "strings": {"Home": 1, "Row": 3}})
        self.assertEqual(packages.content("places.json", [one, two]), one.read_bytes())

    def module(self, name="Kit", files=None, **more):
        folder = self.folder / "repo" / name
        files = {Path(file): self.write(f"repo/{name}/{file}", text) for file, text in ({"A.swift": ""} if files is None else files).items()}
        return packages.Module(**dict(dict(name=name, package=name.lower(), folder=folder, files=files, needs=[], settings=[], local=True), **more))

    def test_a_module_gets_what_swiftpm_adds(self):
        made = packages.sources(None, self.module(files={"A.swift": "let a = Bundle.module\n"}), self.folder / "made")
        self.assertEqual(made[Path("TetherBundle.swift")].read_text(), packages.BUNDLE)
        self.assertEqual(list(packages.sources(None, self.module("Plain"), self.folder / "made")), [Path("A.swift")])
        # The SQLite of iOS, as a package names it for itself.
        self.write("repo/CLite/module.modulemap", 'module CLite [system] {\n    header "/usr/include/sqlite3.h"\n    link "sqlite3"\n}\n')
        made = packages.sources(None, self.module("CLite", {}, headers="include"), self.folder / "made/CLite")
        self.assertNotIn("link", made[Path("include/module.modulemap")].read_text())
        self.assertEqual(made[Path("include/sqlite3.h")].read_text(), "#include <sqlite3.h>\n")

    def test_a_build_has_every_module_as_a_target(self):
        kit = self.module(files={"A.swift": "import Charts"}, needs=["CShapes"], settings=[("define", "NEW"), ("defaultIsolation", "MainActor")])
        text = build.manifest(Path("/runtime"), {}, (), [self.module("CShapes", {"a.c": "", "b.c": ""}, headers="include", settings=[
            ("headerSearchPath", "private")], parts=[Path("a.c")]), kit])
        self.assertIn('.target(name: "CShapes", dependencies: [], sources: ["a.c"], publicHeadersPath: "include", cSettings: [.headerSearchPath("private")])', text)
        self.assertIn('[.swiftLanguageMode(.v5), .define("NEW"), .unsafeFlags(["-default-isolation", "MainActor"]), .unsafeFlags(["-Xfrontend"', text)
        self.assertEqual(text.count('.product(name: "Charts", package: "SwiftUIWeb")'), 1)
        self.assertEqual((text.count('                "CShapes",\n'), text.count('                "Kit",\n')), (2, 1))

    def compiled(self, text, name="Kit", **more):
        return library.Compiled(self.module(name, **more), {Path("A.swift"): text.encode()}, self.folder / "compiled")

    def test_an_edit_in_a_package_is_a_patch_or_opens_the_app_again(self):
        made, work = library.Library(), self.folder
        made.compiled = made.latest = [self.compiled("struct Row { one }")]

        def parse(path, _):
            return [plan.Declaration("body", "Row.body", path.read_text(), "body", node="pattern_binding_decl")]

        with unittest.mock.patch.object(library.plan, "parse", parse), \
                unittest.mock.patch.object(library.plan, "unseen", return_value=False):
            self.assertEqual(made.edit(made.compiled, work), ({}, {}))
            now = [self.compiled("struct Row { two }")]
            self.assertFalse(made.is_latest(now))
            changes, made.touched = made.edit(now, work)
            self.assertEqual([item.text for _, item, _ in changes["Kit"][0][Path("A.swift")]], ["struct Row { two }"])
            # Undone, it still has to take the place of the patch.
            changes, _ = made.edit(made.compiled, work)
            self.assertEqual([item.text for _, item, _ in changes["Kit"][0][Path("A.swift")]], ["struct Row { one }"])
            for other in ([self.compiled("struct Row { two }", local=False)], [self.compiled("struct Row { one }"), self.compiled("", "New")], []):
                with self.subTest(other=other), self.assertRaises(plan.Whole):
                    made.edit(other, work)

    def test_an_app_keeps_running_while_its_packages_change(self):
        """With a compiler and a linker that only note what they are asked for."""
        source = self.write("repo/App/App.swift", "app")
        made = engine.Engine(source.parent, "App", self.folder / "work")
        made.work.mkdir()
        made.runtime = unittest.mock.Mock(memory=10, table=1, symbols=set())
        made.arguments, broken, steps = [], set(), []
        now = dict(app="struct Home { one }", kit="struct Row { one }")

        def body(text):
            """What is in braces is a body, and what comes before them a declaration of its own."""
            head, _, inside = text.partition("{")
            return [plan.Declaration("stored", head.strip(), head, head), plan.Declaration("body", "body", "{" + inside, "body", node="pattern_binding_decl")]

        def compiling(*names):
            for name in names:
                if name in broken:
                    raise engine.CompileError(f"{name} is broken")
            steps.extend(names)

        def link(objects, symbols=frozenset(), first=False):
            made.memory, made.table = (made.library.memory or 10 if first else made.memory) + 10, 2
            return f"{objects}".encode()

        def compile_version(files, declared):
            compiling("app")
            return ["app.o"], (Path(tempfile.mkdtemp(dir=self.folder)), engine.Finished(0))

        def compile_library(self, runtime, found, arguments):
            compiling(*(item.module.name for item in found))
            self.compiled = self.latest = found
            return ["kit.o"]

        def compile_changes(changes, imports=()):
            compiling("patch of " + "+".join(sorted(changes)))
            return made.count, ["patch.o"]

        def update():
            steps.clear()
            files = {Path("App.swift"): source}
            made.parsed = {Path("App.swift"): (now["app"].encode(), [])}
            with unittest.mock.patch.multiple(made, read_assets=lambda _: None, generated=lambda _: {}, parse=lambda _: {
                    Path("App.swift"): body(now["app"])}, texts=lambda: {Path("App.swift"): now["app"]}, link=link,
                    compile_version=compile_version, compile_changes=compile_changes), \
                    unittest.mock.patch.object(engine, "read", lambda *_: [self.compiled(now["kit"])]), \
                    unittest.mock.patch.object(engine, "read_module", return_value=(set(), {"a"}, 0, 0)), \
                    unittest.mock.patch.object(library.Library, "compile", compile_library), \
                    unittest.mock.patch.object(library.plan, "parse", lambda path, _: body(path.read_text())), \
                    unittest.mock.patch.object(engine.build, "check_entry"), \
                    unittest.mock.patch.object(engine.plan, "takes_over", return_value=True):
                why = made.update_to(files, [])
            made.find_lines(files)
            return why, steps[:], [part.kind for part in made.parts() if part.kind != "lines"]

        self.assertEqual(update(), (None, ["Kit", "app"], ["library", "app"]))
        self.assertEqual(update(), (None, [], ["library", "app"]))
        self.assertEqual(made.memory, 30)
        now["kit"] = "struct Row { two }"
        self.assertEqual(update(), (None, ["patch of Kit"], ["library", "app", "edit"]))
        now["app"] = "struct Home { two }"
        self.assertEqual(update(), (None, ["patch of Kit+PreviewApp"], ["library", "app", "edit"]))
        # A new app module goes on with the packages that the page has, and needs the patch for them.
        now["app"] = "struct House { two }"
        self.assertEqual(update(), (None, ["patch of Kit", "app"], ["library", "app", "edit"]))
        self.assertEqual(made.starts, 1)
        parts, library_now = made.parts(), made.library
        for name, text in (("Kit", "struct Line { two }"), ("patch of Kit", "struct Row { three }")):
            broken.update((name, "Kit"))
            now["kit"] = text
            with self.assertRaisesRegex(engine.CompileError, "Kit is broken"):
                update()
            self.assertEqual((made.parts(), made.starts), (parts, 1))
            self.assertIs(made.library, library_now)
            broken.clear()
        now["kit"] = "struct Line { two }"
        self.assertEqual(update(), ("one of its packages changed", ["Kit", "app"], ["library", "app"]))
        self.assertEqual((made.starts, made.memory), (2, 30))

        # Lines of a package's files are followed too, and a patch has lines of its own.
        def lines():
            return json.loads(made.lines.data)
        path = "../Kit/A.swift"
        self.assertEqual(lines(), {"Kit/A.swift": [path, [], []], "PreviewApp/App.swift": ["App.swift", [], []]})
        now["kit"] = "\nstruct Line { two }"
        self.assertEqual(update()[1], [])
        self.assertEqual(lines()["Kit/A.swift"], [path, [[1, 1]], [[1, 1], [2, -1]]])
        now["kit"] = "\nstruct Line { three }"
        self.assertEqual(update()[1], ["patch of Kit"])
        self.assertEqual([place for name, place in lines().items() if re.fullmatch(r"Kit\d+/A.swift", name)], [[path, [], [[1, 1], [2, -1]]]])


if __name__ == "__main__":
    unittest.main()
