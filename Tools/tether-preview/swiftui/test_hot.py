"""What an edit becomes and how it gets to a page. Needs no compiler, except to parse."""

import base64
import contextlib
import gzip
import hashlib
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

    def test_a_line_is_found_where_edits_have_moved_it(self):
        text = "one\ntwo\nthree\nfour\n"
        for now, moves in ((text, []), ("new\n" + text, [[1, 1]]), ("one\nnew\nnew\ntwo\nthree\nfour\n", [[2, 2]]),
                           ("one\nfour\n", [[4, -2]]), ("one\n2\nnew\nthree\nfour\n", [[3, 1]]),
                           ("new\none\ntwo\nfour\n", [[1, 1], [4, 0]]), ("", [])):
            with self.subTest(now=now):
                self.assertEqual(plan.moved(text, now), moves)

    def test_a_line_keeps_its_mark_while_edits_move_or_change_it(self):
        text = 'VStack {\n    Text("a")\n        .bold()\n}\n'
        first = plan.marked("", [], 0, text)
        self.assertEqual(first, (text, [1, 2, 3, 4], 4))
        for now, marks in ((text, [1, 2, 3, 4]),
                           # Another view in front of it, even one that looks the same.
                           (text.replace("    Text", '    Text("a")\n    Text'), [1, 5, 2, 3, 4]),
                           (text.replace("    Text", '    Text("new")\n    Text'), [1, 5, 2, 3, 4]),
                           (text.replace('"a"', '"b"'), [1, 2, 3, 4]),
                           (text.replace(".bold()", ".font(.title)\n        .padding()"), [1, 2, 5, 6, 4]),
                           ('HStack {\n    VStack {\n        Text("a")\n            .bold()\n    }\n}\n', [5, 1, 2, 3, 4, 6]),
                           # Either of the two may be the one that was there.
                           (text.replace('Text("a")', 'Text("b")\n    Text("c")'), [1, 5, 6, 3, 4]),
                           (text.replace('    Text("a")\n', ""), [1, 3, 4]), ("", [])):
            with self.subTest(now=now):
                self.assertEqual(plan.marked(*first, now)[1], marks)
        # No line gets the mark of one that is gone.
        self.assertEqual(plan.marked(*plan.marked(*first, ""), "x")[1:], ([5], 5))
        self.assertEqual(plan.shifts([1, 2, 5, 3, 4]), [[3, 2], [4, -1]])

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

    def test_a_member_that_the_compiler_fills_in_otherwise_needs_a_whole_version(self):
        head = "struct Item: Hashable"
        equal = ("body", "==", "static func == (a: Item, b: Item) -> Bool { a.id == b.id }")
        before = app(STATE, name="Item", head=head)
        with self.assertRaisesRegex(plan.Whole, "is new"):
            plan.patch(before, app(STATE, equal, name="Item", head=head), set())
        added = app(equal, name="Item", head="extension Item")[FILE][0]
        added.key, added.node = added.head, "extension_decl"
        with self.assertRaisesRegex(plan.Whole, "something new"):
            plan.patch(before, app(STATE, name="Item", head=head, more=[added]), set())
        other = ("body", "twice()", "func twice() -> Int { id * 2 }")
        self.assertEqual(len(plan.patch(before, app(STATE, other, name="Item", head=head), set())[0]), 1)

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
            self.assertEqual([item.start for item in plan.flat(items[1:])], [2, 3, 4, 5])
            # A patch says where its code is.
            self.assertIn('{\n#sourceLocation(file: "App.swift", line: 4)\n@_dynamicReplacement(for: body)', plan.render(
                {path: [("A", items[1].members[1], True)]}, {path: items}, "PreviewApp", 1)[path])
            path.write_text("let word = /a b+/\n")
            self.assertEqual([item.name for item in plan.parse(path, engine.TARGET)], ["word"])
            # The parser leaves out what is under a condition, here the whole file.
            path.write_text("#if DEBUG\nlet a = 1\n#endif\n")
            self.assertEqual(plan.parse(path, engine.TARGET), [])
            path.write_text("struct A {")
            with self.assertRaises(SyntaxError):
                plan.parse(path, engine.TARGET)

    @unittest.skipUnless(shutil.which("swiftc"), "needs the Swift compiler")
    def test_an_extension_of_any_type_is_read(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "App.swift"
            path.write_text("struct Item {}\nextension [Item] { var total: Int { count } }\n"
                            "extension Item? { func go() {} }\n"
                            "extension Item: Hashable {}\nextension Array where Element == Item {}\n")
            items = plan.parse(path, engine.TARGET)
            self.assertEqual([(item.path, item.generic) for item in items],
                             [("Item", False), ("[Item]", True), ("Item?", True), ("Item", False), ("Array", False)])
            # Nothing registers members of a generic type.
            self.assertNotIn("[Item]", plan.register(items, 0))

    @unittest.skipUnless(shutil.which("swiftc"), "needs the Swift compiler")
    def test_previews_are_told_apart_and_older_ones_are_registered(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "App.swift"
            path.write_text('import SwiftUI\n#Preview { Text("a") }\n#Preview { Text("b") }\n\n'
                            "struct Home_Previews: PreviewProvider {\n    static var previews: some View { Home() }\n}\n")
            before = plan.parse(path, engine.TARGET)
            self.assertEqual([(item.node, item.line) for item in before[1:]],
                             [("macro_expansion_decl", 2), ("macro_expansion_decl", 3), ("struct_decl", 5)])
            self.assertEqual(len({item.key for item in before}), 4)
            self.assertIn('hot.preview("App.swift", 5, "Home", Home_Previews.self)', plan.register(before, 0, "App.swift"))
            # A line that moves is no edit. Nothing else names one unnamed preview or the other.
            path.write_text("// Hi\n" + path.read_text())
            self.assertEqual(plan.patch({path: before}, {path: plan.parse(path, engine.TARGET)}, set()), ({}, set()))
            # The app finds its previews as a whole version of it comes.
            text, older = path.read_text(), "struct %s: PreviewProvider { static var previews: some View { Home() } }\n"
            for edited in (text.replace('"b"', '"c"'), text + older % "More_Previews", text + "enum All {\n" + older % "More" + "}\n"):
                path.write_text(edited)
                with self.assertRaises(plan.Whole):
                    plan.patch({path: before}, {path: plan.parse(path, engine.TARGET)}, set())

    def test_a_declaration_has_all_of_its_last_token(self):
        for token in ("1", "1.5", "1_000.25e-3", "0x1.8p3", "0xFF", '""', '"a \\" b"', '"a \\(f("b)", (1))) c"',
                      '"""\n a "b" \\(1)\n """', '#"a "b" \\#(g("c"))"#', "#/a b\\/#c/#", "name", "é", "`default`", "#line",
                      "...", "?", ")", "}"):
            for after in ("\n", " // one", "/* two */", " }"):
                with self.subTest(token=token, after=after):
                    data = f"let a = {token}{after}".encode()
                    self.assertEqual(data[8:plan.token_end(data, 8)].decode(), token)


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

    def compiling(self, folder):
        """An engine whose app runs, with a compiler and a linker that only write files."""
        made = object.__new__(engine.Engine)
        made.work, made.registers, made.compiled, made.parsed = Path(folder), False, None, {FILE: (b"1", [])}
        made.runtime = unittest.mock.Mock(memory=100, table=10, symbols=set())
        made.arguments = ["-plugin-path", "a", "-load-plugin-executable", "b"]
        made.count, made.starts, made.memory, made.table = 4, 1, 300, 30
        old = made.work / "module3"
        old.mkdir()
        made.module, made.app, made.patch = (old, engine.Finished(0)), engine.Part(4, "app", b"old"), None
        made.latest = made.running = app(STATE)
        made.latest_texts, made.touched, made.app_symbols = {}, set(), set()
        made.library, made.settings = engine.Library(), []
        made.compile = lambda *_: None
        for change in (unittest.mock.patch.object(engine.build, "check_entry"),
                       unittest.mock.patch.object(engine.subprocess, "Popen", lambda *_, **__: engine.Finished(0))):
            change.start()
            self.addCleanup(change.stop)
        return made

    def test_a_version_that_does_not_link_leaves_the_one_that_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            made = self.compiling(folder)

            def run(command, **_):
                (made.work / "app.wasm").write_bytes(b"new")

            before = made.starts, made.memory, made.table, made.module, made.app, made.running
            with unittest.mock.patch.object(engine.subprocess, "run", run), \
                    unittest.mock.patch.object(engine, "read_module", return_value=({"lost"}, set(), 500, 50)):
                # It would have to open again, as an app with a delegate does.
                with self.assertRaisesRegex(engine.CompileError, "does not have: lost"):
                    made.compile_app({FILE: FILE}, app(STATE, BODY))
                self.assertEqual((made.starts, made.memory, made.table, made.module, made.app, made.running), before)
                self.assertEqual([path.name for path in made.work.glob("module*")], ["module3"])
                made.runtime.symbols = {"lost"}
                self.assertIn("only runs as it opens", made.compile_app({FILE: FILE}, app(STATE, BODY)))
            self.assertEqual((made.starts, made.memory, made.table), (2, 500, 50))
            self.assertEqual(made.module[0].name, "module6")

    def test_a_run_that_was_stopped_does_not_block_the_next(self):
        with tempfile.TemporaryDirectory() as folder:
            made = self.compiling(folder)
            for name in ("module2", "module5"):
                (made.work / name).mkdir()
                (made.work / name / "PreviewApp.swiftmodule").write_text("left over")
            _, module = made.compile_version({FILE: FILE}, app(STATE))
            self.assertEqual(module[0].name, "module5")
            self.assertEqual(list(module[0].iterdir()), [])
            # The saved state still names the version before, until this run is over.
            self.assertEqual(sorted(path.name for path in made.work.glob("module*")), ["module3", "module5"])

    def test_another_pinned_runtime_gets_its_own_copy(self):
        with tempfile.TemporaryDirectory() as folder:
            cache, copies = Path(folder), []
            pinned = cache / "pinned"
            pinned.mkdir()
            (pinned / "a").write_text("x")

            def clone(*command):
                Path(command[-1]).mkdir()

            with unittest.mock.patch.multiple(runtime, RUNTIME_CHANGES=[("a", "x", "y", 1)], ADDED=()), \
                    unittest.mock.patch.object(runtime.build, "fetch_runtime", return_value=pinned), \
                    unittest.mock.patch.object(runtime.build, "patched_files", lambda _: {}), \
                    unittest.mock.patch.object(runtime.build, "run", clone):
                for commit in ("one", "two", "one"):
                    with unittest.mock.patch.object(runtime.build, "RUNTIME_COMMIT", commit):
                        copies.append(runtime.patched(cache))
            self.assertEqual(copies[0], copies[2])
            self.assertNotEqual(copies[0], copies[1])
            self.assertEqual((copies[1] / "a").read_text(), "y")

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

    def test_an_edit_that_breaks_tether_preview_does_not_end_the_watching(self):
        now = self.update(TypeError("no"))
        self.assertEqual((now["status"], now["parts"]), ("failed", self.first["parts"]))
        self.assertIn("TypeError", now["message"])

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


class ReadyTests(unittest.TestCase):
    """A runtime that another computer built, with a file on this one in place of the server."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)

    def made(self, name):
        made = runtime.Runtime.__new__(runtime.Runtime)
        made.key, made.folder = "a version", self.folder / name
        made.kit, made.source = made.folder / "kit", made.folder / "runtime-1"
        made.folder.mkdir()
        return made

    def get(self, made, ready):
        (self.folder / "ready.json").write_text(json.dumps(ready))
        with (unittest.mock.patch.object(runtime, "READY", self.folder / "ready.json"),
              contextlib.redirect_stderr(io.StringIO()) as said):
            return made.download(), said.getvalue()

    def test_a_computer_takes_the_build_of_another(self):
        one, other = self.made("one"), self.made("other")
        for name, text in {"maps/A.modulemap": f'umbrella header "{one.source}/A.h"', "macros/AMacros": "program", "key": "a version",
                           "wasm.txt": "code"}.items():
            (one.kit / name).parent.mkdir(parents=True, exist_ok=True)
            (one.kit / name).write_text(text)
        (one.kit / "macros/AMacros").chmod(0o755)
        (one.kit / "macros/libA.so").symlink_to("/usr/lib/libA.so")
        ready = dict(key="a version", url=self.folder.as_uri() + "/files", files=one.pack(self.folder / "files"))
        self.assertEqual(self.get(other, ready)[0], True)
        self.assertEqual((other.kit / "maps/A.modulemap").read_text(), f'umbrella header "{other.source}/A.h"')
        self.assertEqual(sorted(path.name for path in other.kit.rglob("*") if path.is_file()), ["A.modulemap", "AMacros", "wasm.txt"])
        self.assertTrue(os.access(other.kit / "macros/AMacros", os.X_OK))

        other = self.made("third")
        name = runtime.COMPUTER + ".tar.xz"
        self.assertEqual(self.get(other, {}), (False, ""))
        self.assertEqual(self.get(other, {**ready, "key": "an older version"}), (False, ""))
        self.assertEqual(self.get(other, {**ready, "files": {}}), (False, ""))
        with unittest.mock.patch.dict(os.environ, TETHER_PREVIEW_BUILD_RUNTIME="1"):
            self.assertEqual(self.get(other, ready), (False, ""))
        found, said = self.get(other, {**ready, "files": {name: hashlib.sha256(b"").hexdigest()}})
        self.assertFalse(found)
        self.assertIn("not the file that Tether expects", said)
        found, said = self.get(other, {**ready, "url": ready["url"] + "/gone"})
        self.assertFalse(found)
        self.assertIn("so it is built here", said)
        self.assertFalse(other.kit.exists())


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

    def run_share(self, *step, why=None, sent=False):
        FakeEngine.next, FakeEngine.why = list(step), why
        with contextlib.redirect_stdout(io.StringIO()) as output, contextlib.redirect_stderr(io.StringIO()) as self.notes:
            share.share(self.source, self.site, "Stay", "iphone", None, sent)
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
        self.assertEqual(self.run_share(first, edit, sent=True), "")
        self.assertIn("Nothing changed", self.notes.getvalue())

    def test_what_may_not_have_arrived_is_printed_again(self):
        def paths(output):
            return [item["path"].split("-", 1)[1] for call in json.loads(output) for item in call]

        first, whole, patch = engine.Part(1, "app", b"1"), engine.Part(2, "app", b"2"), engine.Part(3, "edit", b"3")
        self.run_share(first)
        self.assertEqual(paths(self.run_share(whole)), ["2-0", "2"])
        self.assertEqual(paths(self.run_share(whole)), ["2-0", "2"], "also without another edit")
        self.assertEqual(paths(self.run_share(whole, patch)), ["2-0", "3-0", "3"])
        self.assertEqual(paths(self.run_share(whole, engine.Part(4, "edit", b"4"), sent=True)), ["4-0", "4"])
        self.assertEqual([part["pieces"] for part in json.loads(
            next(Path(f"{self.site}-edit").glob("edits-*")).read_text())["parts"]], [1, 1])

    def test_a_run_that_is_stopped_can_be_repeated(self):
        first, edit = engine.Part(1, "app", b"1"), engine.Part(2, "edit", b"2")
        self.run_share(first)
        with unittest.mock.patch.object(share, "write_folder", side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            self.run_share(first, edit)
        self.assertEqual(self.published()["version"], 1)
        self.assertTrue(self.run_share(first, edit))
        self.assertEqual(self.published()["version"], 2)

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
        self.source, self.name, self.starts, self.made, self.folders = source, name, 0, [], []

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
