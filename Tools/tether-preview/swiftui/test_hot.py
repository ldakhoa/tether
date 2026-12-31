"""What an edit becomes and how it gets to a page. Needs no compiler, except to parse."""

import base64
import contextlib
import gzip
import io
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
import unittest.mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from hot import engine, plan, runtime, share, watch

FILE = Path("App.swift")


def app(*members, name="Home", head="struct Home: View", more=()):
    """A file with one type. A member is (kind, key, text)."""
    made = plan.Declaration("type", name, "", name, name, head, "struct_decl")
    for kind, key, text in members:
        node = "func_decl" if "func " in text else "pattern_binding_decl"
        head = plan.squeeze(text.split("{")[0])
        made.members.append(plan.Declaration(kind, f"{name}.{key}", text, key.split("(")[0], head=head, node=node, owner=made))
    return {FILE: [made, *more]}


STATE = ("stored", "count", "@State private var count = start")
BODY = ("body", "body", 'var body: some View { Text("Hi") }')
START = ("stored", "start", "static let start = 1")


class PlanTests(unittest.TestCase):
    def test_an_edited_body_is_a_patch_that_keeps_the_rest(self):
        now = app(STATE, ("body", "body", 'var body: some View { Text("Hello") }'))
        files, replaced = plan.patch(app(STATE, BODY), now, set())
        self.assertEqual(replaced, {(FILE, "Home.body")})
        text = plan.render(files, now, "PreviewApp", 3)[FILE]
        self.assertIn('@_private(sourceFile: "App.swift") import PreviewApp', text)
        self.assertIn('@_dynamicReplacement(for: body) var __hot3_body: some View { Text("Hello") }', text)
        self.assertNotIn("count", text)

    def test_undoing_an_edit_puts_the_first_body_back(self):
        files, _ = plan.patch(app(STATE, BODY), app(STATE, BODY), {(FILE, "Home.body")})
        self.assertEqual([item.key for _, item, _ in files[FILE]], ["Home.body"])
        self.assertEqual(plan.patch(app(BODY), app(BODY), set()), ({}, set()))

    def test_storage_removals_and_opaque_results_need_a_whole_version(self):
        shape = ("body", "shape", "var shape: some Shape { Circle() }")
        other = ("body", "shape", "var shape: some Shape { Capsule() }")
        for before, now in ((app(BODY), app(BODY, STATE)), (app(BODY, STATE), app(BODY)),
                            (app(shape), app(other)),
                            (app(BODY), app(BODY, head="struct Home: View, Codable")),
                            (app(BODY), {})):
            with self.subTest(now=now), self.assertRaises(plan.Whole):
                plan.patch(before, now, set())

    def test_only_values_that_an_edit_reaches_start_over(self):
        other = ("stored", "name", '@State var name = ""')
        before = app(START, STATE, other)
        now = app(("stored", "start", "static let start = 5"), STATE, other)
        self.assertEqual(plan.forgotten(before, now), ["Home.count", "Home.start"])
        self.assertEqual(plan.forgotten(before, app(START, STATE, other, BODY)), [])

    def test_a_types_own_extension_names_its_private_members(self):
        inner = plan.Declaration("type", "Kind", "", "Kind", "Home.Kind", "private enum Kind", "enum_decl")
        files = app(("stored", "start", "private static var start = 1"))
        inner.owner = files[FILE][0]
        inner.members.append(plan.Declaration("stored", "Home.Kind.x", "static var x = 1", "x", static=True, owner=inner))
        files[FILE][0].members.append(inner)
        files[FILE][0].members[0].static = True
        text = plan.register(files[FILE], 0)
        self.assertIn("extension Home {", text)
        self.assertIn('hot.value("Home.start"', text)
        self.assertIn('hot.type("Home.Kind"', text)
        self.assertNotIn("Home.Kind.x", text)

    def test_spaces_and_slashes_in_a_string_count(self):
        for before, now in (('Text("a b")', 'Text("a  b")'), ('Text("x // one")', 'Text("x // two")'),
                            ('Text("""\n a\n """)', 'Text("""\n  a\n """)'), ("x = /a b/", "x = /a  b/")):
            with self.subTest(now=now):
                files, _ = plan.patch(app(("body", "body", f"var body: some View {{ {before} }}")),
                                      app(("body", "body", f"var body: some View {{ {now} }}")), set())
                self.assertEqual(len(files), 1)
        self.assertEqual(plan.code("var a: Int {\n  // one\n\n    b   + c // two\n}"), "var a: Int {\nb + c\n}")

    def test_an_edit_that_no_declaration_shows_is_not_dropped(self):
        before, now = app(STATE, BODY), app(BODY, STATE)
        self.assertTrue(plan.unseen(before, now, {FILE: "a b"}, {FILE: "b a"}))
        self.assertFalse(plan.unseen(before, now, {FILE: "a"}, {FILE: "a"}))
        edited = app(STATE, ("body", "body", "var body: some View { Text(name) }"))
        self.assertFalse(plan.unseen(before, edited, {FILE: "a"}, {FILE: "b"}))

    def test_the_files_that_use_an_edited_type_are_compiled_again(self):
        before = app(STATE, BODY)
        self.assertEqual(plan.reached(before, app(STATE, ("body", "body", "var body: some View { Text(name) }"))), set())
        self.assertEqual(plan.reached(before, app(BODY)), {"Home"})
        self.assertEqual(plan.reached(before, app(STATE, BODY, head="struct Home: View, Codable")), {"Home"})
        self.assertEqual(plan.reached(before, {}), {"Home"})

    def test_what_only_runs_as_the_app_opens_is_known(self):
        def files(head, *members):
            made = app(*members, name="Stay", head=head)
            made[FILE][0].main = True
            return made

        scene = ("body", "body", "var body: some Scene { WindowGroup { Home() } }")
        delegate = ("stored", "delegate", "@UIApplicationDelegateAdaptor(Delegate.self) var delegate")
        self.assertTrue(plan.takes_over(files("struct Stay: App", scene)))
        self.assertIn("tether_hot_take_over", plan.entry(files("struct Stay: App", scene)))
        for case in (files("struct Stay: App", scene, delegate), files("class Stay: UIResponder", scene), app(BODY)):
            self.assertFalse(plan.takes_over(case))
            self.assertNotIn("tether_hot_take_over", plan.entry(case))
        self.assertIn("Stay.main()", plan.entry(files("struct Stay: App", scene, delegate)))
        self.assertNotIn("main()", plan.entry(app(BODY)))
        with self.assertRaisesRegex(plan.Whole, "UIKit"):
            plan.patch(files("class Stay: UIResponder", scene), files("class Stay: UIResponder", scene), set())

    def test_a_uikit_object_is_made_again(self):
        def screen(text):
            return app(("body", "viewDidLoad()", "override func viewDidLoad() { " + text + " }"),
                       name="Screen", head="final class Screen: UIViewController")

        with self.assertRaises(plan.Whole):
            plan.patch(screen("a()"), screen("b()"), set())

    def test_argument_labels(self):
        for text, expected in (("f()", "()"), ("f(a b: Int, _ c: [Int: X])", "(a:_:)"),
                               ("f(run: (Int, Int) -> Void, b: Int) -> Bool", "(run:b:)")):
            self.assertEqual(plan.labels(text), expected)

    @unittest.skipUnless(shutil.which("swiftc"), "needs the Swift compiler")
    def test_the_compilers_syntax_tree_is_read(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "App.swift"
            path.write_text('import SwiftUI\n@main struct A: App {\n    @State private var n = 1\n'
                            '    var body: some Scene { WindowGroup { Text("é") } }\n    func go(to x: Int) {}\n}\n')
            items = plan.parse(path, engine.TARGET)
            self.assertEqual([(i.kind, i.name) for i in plan.flat(items)],
                             [("import", ""), ("type", "A"), ("stored", "n"), ("body", "body"), ("body", "go")])
            self.assertTrue(items[1].main)
            self.assertTrue(items[1].members[0].text.startswith("@State"))
            path.write_text("struct A {")
            with self.assertRaises(SyntaxError):
                plan.parse(path, engine.TARGET)


class EngineTests(unittest.TestCase):
    def test_a_modules_needs_and_sizes_are_read(self):
        def section(kind, body):
            return bytes([kind, len(body)]) + body

        def text(name):
            return bytes([len(name)]) + name.encode()

        imports = (b"\x04" + text("env") + text("run") + b"\x00\x00" + text("env") + text("memory") + b"\x02\x00\x03"
                   + text("env") + text("__indirect_function_table") + b"\x01\x70\x00\x81\x01"
                   + text("GOT.mem") + text("value") + b"\x03\x7f\x01")
        data = b"\0asm\1\0\0\0" + section(2, imports) + section(7, b"\x01" + text("start") + b"\x00\x00")
        self.assertEqual(runtime.read_module(data), ({"run", "value"}, {"start"}, 3 * runtime.PAGE, 129))

    def test_only_errors_are_shown_with_the_apps_own_paths(self):
        output = ("/w/source/A.swift:1:2: warning: unused\n 1 | let a\n"
                  "/w/source/A.swift:3:4: error: cannot find 'b'\n 3 | b\n/w/source/A.swift:3:4: note: here\n")
        self.assertEqual(engine.readable(output, "/w/source"), "A.swift:3:4: error: cannot find 'b'\n 3 | b")

    def test_a_mistake_in_the_app_is_told_from_one_in_what_was_added(self):
        made = object.__new__(engine.Engine)
        made.parsed = {FILE: (b"one\ntwo", [])}
        self.assertFalse(made.is_added("App.swift:2:1: error: no\n 2 | two"))
        self.assertTrue(made.is_added("App.swift:3:1: error: no\n 3 | added"))
        self.assertTrue(made.is_added("TetherHotEntry.swift:1:1: error: no"))

    def test_a_file_that_stays_the_same_keeps_its_date(self):
        with tempfile.TemporaryDirectory() as folder:
            made = object.__new__(engine.Engine)
            made.work, made.registers, made.compiled = Path(folder), False, None
            other = Path("Row.swift")
            now = {**app(STATE, BODY), other: []}
            made.parsed = {FILE: (b"struct Home {}", []), other: (b"let row = Home()", [])}
            for path in made.write(now, now):
                os.utime(path, ns=(1, 1))

            def written(now):
                made.write(now, now)
                return {path.name for path in (made.work / "source").iterdir() if path.stat().st_mtime_ns != 1}

            made.compiled = now
            self.assertEqual(written(now), set())
            # A change to what others see of a type compiles its users in the same step.
            self.assertIn("Row.swift", written({**app(BODY), other: []}))

    def test_every_change_to_the_runtime_names_one_place(self):
        for name, old, new, count in runtime.RUNTIME_CHANGES:
            self.assertGreaterEqual(count, 1)
            self.assertNotEqual(old, new, name)
        for name in runtime.ADDED:
            self.assertTrue((HERE / "hot" / Path(name).name).is_file())

    def test_a_librarys_symbols_are_read_from_its_index(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "libtest.a"
            names = b"malloc\0$s4Test\0symbolic $s\0"
            index = (3).to_bytes(4, "big") + bytes(12) + names
            path.write_bytes(b"!<arch>\n" + b"/".ljust(48) + str(len(index)).encode().ljust(10) + b"`\n" + index)
            self.assertEqual(runtime.archive_symbols(path), {"malloc", "$s4Test"})
            path.write_bytes(b"something else")
            with self.assertRaisesRegex(ValueError, "no index"):
                runtime.archive_symbols(path)


class WatchTests(unittest.TestCase):
    def setUp(self):
        self.engine, self.state = FakeEngine(), watch.State((b"<html>", b"notices"))
        self.first = self.update([engine.Part(1, "app", b"wasm")])

    def update(self, step, why=None):
        self.engine.next, self.engine.why = step, why
        with contextlib.redirect_stderr(io.StringIO()):
            watch.update(self.engine, self.state)
        return json.loads(self.state.after(0))

    def test_an_edit_is_served_beside_the_app_it_is_for(self):
        now = self.update([engine.Part(1, "app", b"wasm"), engine.Part(2, "edit", b"patch", ["Home.count"])])
        self.assertEqual(now["build"], self.first["build"])
        self.assertEqual(now["parts"][1], dict(path="/parts/2", kind="edit", forget=["Home.count"]))
        self.assertEqual(self.state.parts, {"/parts/1": b"wasm", "/parts/2": b"patch"})

    def test_a_mistake_leaves_the_code_that_runs(self):
        now = self.update(engine.CompileError("App.swift:1:1: error: no"))
        self.assertEqual((now["status"], now["message"]), ("failed", "App.swift:1:1: error: no"))
        self.assertEqual((now["parts"], now["starts"]), (self.first["parts"], self.first["starts"]))
        self.assertGreater(now["version"], self.first["version"])

    def test_an_app_that_opens_again_says_why(self):
        now = self.update([engine.Part(3, "app", b"new")], why="there is no room")
        self.assertEqual(now["message"], "The app was opened again, because there is no room.")
        self.assertEqual(now["starts"], self.first["starts"] + 1)
        self.assertEqual(now["build"], self.first["build"])

    def test_a_save_during_the_first_build_is_an_edit(self):
        class Done(Exception):
            pass

        with tempfile.TemporaryDirectory() as folder:
            self.engine.source = Path(folder) / "App.swift"
            self.engine.source.write_text("1")
            seen = watch.stamps(self.engine.source)
            os.utime(self.engine.source, ns=(1, 1))
            with unittest.mock.patch.object(watch, "update", side_effect=Done), \
                    unittest.mock.patch.object(watch, "POLL_SECONDS", 0), self.assertRaises(Done):
                watch.follow(self.engine, self.state, seen)


class ShareTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name).resolve()
        self.source, self.site = self.folder / "Stay.swift", self.folder / "site"
        self.source.write_text("1")
        for change in (unittest.mock.patch.dict(os.environ, TETHER_SWIFTUI_CACHE=str(self.folder / "cache")),
                       unittest.mock.patch.object(share, "Engine", FakeEngine),
                       unittest.mock.patch.object(share.build, "export", self.export)):
            change.start()
            self.addCleanup(change.stop)

    def export(self, viewer, notices, output, name, device, tether, more):
        output.mkdir()
        self.more = more

    def run_share(self, *step, why=None):
        FakeEngine.next, FakeEngine.why = list(step), why
        with contextlib.redirect_stdout(io.StringIO()) as output, contextlib.redirect_stderr(io.StringIO()) as self.notes:
            share.share(self.source, self.site, "Stay", "iphone", None)
        return output.getvalue()

    def published(self):
        return json.loads((self.site / "edits.json").read_text())

    def test_the_folder_has_the_app_and_a_later_run_only_what_changed(self):
        first = engine.Part(1, "app", b"wasm")
        self.assertEqual(self.run_share(first), f"{self.site}\n")
        self.assertEqual(self.published()["share"], self.more["share"])
        edit = engine.Part(2, "edit", os.urandom(200_000), ["Home.count"])
        (call,) = json.loads(self.run_share(first, edit))
        name = self.more["share"]
        self.assertEqual([item["path"] for item in call], [f"parts/{name}-2-0", f"parts/{name}-2-1", f"edits/{name}-2"])
        files = [json.loads(Path(item["file_path"]).read_text()) for item in call]
        self.assertEqual(gzip.decompress(base64.b64decode(files[0]["data"] + files[1]["data"])), edit.data)
        self.assertEqual([part["pieces"] for part in files[2]["parts"]], [0, 2])
        # Whoever publishes the folder again has everything in it.
        self.assertEqual((self.published()["version"], [part["pieces"] for part in self.published()["parts"]]), (2, [0, 0]))
        self.assertEqual(sorted(path.name for path in (self.site / "parts").iterdir()), ["1.txt", "2.txt"])
        self.assertEqual(self.run_share(first, edit), "")
        self.assertIn("Nothing changed", self.notes.getvalue())

    def test_no_call_or_document_is_larger_than_the_database_takes(self):
        self.run_share(engine.Part(1, "app", b"wasm"))
        calls = json.loads(self.run_share(engine.Part(2, "app", os.urandom(2_000_000)), why="there is no room"))
        self.assertIn("opens again", self.notes.getvalue())
        self.assertGreater(len(calls), 2)
        for call in calls:
            sizes = [Path(item["file_path"]).stat().st_size for item in call]
            self.assertLess(max(sizes), 256 << 10)
            self.assertLess(sum(sizes), 960 << 10)
        # The page hears of the edit once all of it is there.
        self.assertTrue(calls[-1][-1]["path"].startswith("edits/"))

    def test_only_a_folder_that_fits_takes_edits(self):
        self.run_share(engine.Part(1, "app", b"wasm"))
        with unittest.mock.patch.object(FakeEngine, "KEY", "another"), self.assertRaisesRegex(ValueError, "new folder"):
            self.run_share(engine.Part(2, "app", b"wasm"))
        self.site = self.folder / "other"
        self.site.mkdir()
        with self.assertRaisesRegex(ValueError, "was not written from"):
            self.run_share(engine.Part(1, "app", b"wasm"))


class FakeEngine:
    KEY, next, why = "a build", [], None

    def __init__(self, source=None, name=None, work=None):
        self.source, self.name, self.starts, self.made = source, name, 0, []

    def resume(self):
        self.runtime = unittest.mock.Mock(key=self.KEY)

    def pause(self):
        self.runtime = None

    def start(self):
        self.resume()
        self.starts, self.made = 1, self.next
        return b"<html>", b"notices"

    def update(self):
        if isinstance(self.next, Exception):
            raise self.next
        self.made = self.next
        self.starts += bool(self.why)
        return self.why

    def parts(self):
        return self.made


if __name__ == "__main__":
    unittest.main()
