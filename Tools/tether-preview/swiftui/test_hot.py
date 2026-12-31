"""What an edit becomes: a patch, a whole version or a restart. Needs no compiler, except to parse."""

import contextlib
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
from hot import engine, plan, watch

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
        self.assertEqual(engine.read_module(data), ({"run", "value"}, {"start"}, 3 * engine.PAGE, 129))

    def test_only_errors_are_shown_with_the_apps_own_paths(self):
        output = ("/w/source/A.swift:1:2: warning: unused\n 1 | let a\n"
                  "/w/source/A.swift:3:4: error: cannot find 'b'\n 3 | b\n/w/source/A.swift:3:4: note: here\n")
        self.assertEqual(engine.readable(output, "/w/source"), "A.swift:3:4: error: cannot find 'b'\n 3 | b")

    def test_only_the_folders_of_earlier_modules_are_removed(self):
        with tempfile.TemporaryDirectory() as folder:
            made = object.__new__(engine.Engine)
            made.work, made.count = Path(folder), 1
            (made.work / "PreviewApp1").mkdir()
            (made.work / "PreviewApp1.swiftmodule").write_text("")
            self.assertEqual(made.next_folder()[1], "PreviewApp2")
            self.assertEqual(sorted(path.name for path in made.work.iterdir()), ["PreviewApp1.swiftmodule", "PreviewApp2"])

    def test_every_change_to_the_runtime_names_one_place(self):
        for name, old, new, count in engine.RUNTIME_CHANGES:
            self.assertGreaterEqual(count, 1)
            self.assertNotEqual(old, new, name)


class WatchTests(unittest.TestCase):
    def setUp(self):
        self.engine, self.state = FakeEngine(), watch.State()
        self.state.set("ready", page=(b"<html>", b"notices"))
        self.first = json.loads(self.state.after(0))

    def update(self, step):
        self.engine.next = step
        with contextlib.redirect_stderr(io.StringIO()):
            watch.update(self.engine, self.state)
        return json.loads(self.state.after(0))

    def test_an_edit_is_served_as_a_module_of_the_same_build(self):
        now = self.update([engine.Module(4, b"wasm", True, ["Home.count"])])
        self.assertEqual(now["build"], self.first["build"])
        self.assertEqual(now["modules"], [dict(path="/modules/4", isWhole=True, forget=["Home.count"])])
        self.assertEqual(self.state.modules["/modules/4"], b"wasm")

    def test_a_mistake_leaves_the_code_that_runs(self):
        before = self.update([engine.Module(4, b"wasm", True)])
        now = self.update(engine.CompileError("App.swift:1:1: error: no"))
        self.assertEqual((now["status"], now["modules"]), ("failed", before["modules"]))
        self.assertGreater(now["version"], before["version"])

    def follow(self, seen, source=Path("App.swift")):
        """Follow the source until something is done about it. Returns whether that was a new build."""
        class Done(Exception):
            pass

        self.engine.source, self.engine.next = source, []
        done = unittest.mock.Mock(side_effect=Done)
        with unittest.mock.patch.object(watch, "update", done), unittest.mock.patch.object(watch, "POLL_SECONDS", 0), \
                self.assertRaises(Done):
            watch.follow(self.engine, self.state, seen)
        return self.engine.running is None

    def test_a_save_during_the_first_build_is_an_edit(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "App.swift"
            source.write_text("1")
            seen = watch.stamps(source)
            os.utime(source, ns=(1, 1))
            self.assertFalse(self.follow(seen, source))

    def test_an_app_that_stops_as_it_opens_is_built_again_once(self):
        self.state.stopped = "another build"
        self.assertFalse(self.state.take_stopped())
        self.state.stopped = self.first["build"]
        self.assertTrue(self.follow(None))
        self.assertFalse(self.state.take_stopped())

    def test_a_restart_is_another_build_without_modules(self):
        self.update([engine.Module(4, b"wasm", True)])
        now = self.update(engine.Restart("an asset or resource changed"))
        self.assertNotEqual(now["build"], self.first["build"])
        self.assertEqual((now["status"], now["modules"]), ("ready", []))


class FakeEngine:
    running = "an app"

    def reset(self, reason):
        self.running = None

    def update(self):
        if isinstance(self.next, Exception):
            raise self.next

    def modules(self):
        return self.next

    def start(self):
        return b"<html>2", b"notices"


if __name__ == "__main__":
    unittest.main()
