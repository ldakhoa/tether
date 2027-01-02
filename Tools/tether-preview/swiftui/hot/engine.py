"""Compile a SwiftUI app, and then each edit to it, into WebAssembly modules for the page that shows it.

The page has the runtime and no app (runtime.py). An app is one module, which the page loads and
starts. After that an edit becomes one of these:

- a patch: only the functions that changed, for the app that runs (`plan.patch`);
- a whole version: the app's module again, which takes over from the one that runs and keeps its
  state (HotReload.swift). Only the files that the edit affects are compiled;
- new assets, which the app that runs reads again;
- where the lines of the running code are in the source now, which moves with any edit.

The app's Swift packages are a module before it (library.py). An edit in one is a patch too, or else the
packages and the app are compiled again and the app is opened again.
"""

from dataclasses import dataclass, field
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

import build
from packages import Packages
from hot import plan
from hot.library import JOBS, REPLACEABLE, Library, driver, flags_for, read
from hot.runtime import PAGE, TARGET, Runtime, read_module

# Kept free for modules after the runtime's own memory and function table (hot.js).
ROOM_PAGES, ROOM_TABLE = 2048, 200_000
MODULE = "PreviewApp"
SKIPPED_ASSETS = {".swift", ".md", ".txt"}


class CompileError(Exception):
    """The source does not compile. The app that runs is not affected."""


class NoRoom(Exception):
    """The page has no room for more code."""


@dataclass
class Part:
    """One thing for the page to load. With the parts before it, it makes the current app."""
    number: int
    kind: str  # assets, library (its packages), app (the whole app), edit (a patch, with everything since the app it is for) or lines
    data: bytes
    forget: list = field(default_factory=list)


@dataclass
class Finished:
    """A process that has ended, for an engine that is kept in a file."""
    returncode: int

    def wait(self):
        return self.returncode


def readable(output, folder):
    """The compiler's errors with paths as the app has them, without its warnings and notes."""
    lines, keep = [], False
    for line in output.replace(str(folder) + "/", "").splitlines():
        found = re.match(r".*?:\d+:\d+: (\w+):", line)
        if found or re.match(r"(error|warning|note):", line):
            keep = "error" in (found[1] if found else line[:5])
        if keep:
            lines.append(line)
    return "\n".join(lines)[:4000] or output[:4000]


class Engine:
    def __init__(self, source, name=None, work=None):
        """`work` is an empty folder for what the compiler writes. Without one, any that is free."""
        self.source = source.resolve(strict=True)
        self.name = name or self.source.stem
        self.work, self.lock = work, None
        # `starts` counts how often the app had to be opened again.
        self.count = self.starts = 0
        self.memory = self.table = None
        self.parsed, self.assets, self.app, self.patch, self.lines = {}, None, None, None, None
        # What the running version and the patch were compiled from: (what the compiler called the module,
        # its name, {file: text}).
        self.app_source, self.patch_source = [], []
        # What tells each line of the source from the others through all edits: {path: what `plan.marked` has}.
        self.marks = {}
        self.others = self.latest = self.compiled = None
        self.library, self.folders, self.settings = Library(), [], []
        # The running version as a module that a patch imports: the folder it is in, and the compiler
        # that may still be writing it.
        self.module = None
        # Whether shared values and types are registered. Not if the lines for it do not compile.
        self.registers = True

    def start(self):
        """Compile the app for the first time. Returns the page to load it into, and its licenses."""
        build.check_tools()
        packages = Packages(self.source, build.swift_sources(self.source))
        build.check_entry(packages.files)
        if not self.work:
            self.take_folder()
        self.resume()
        page = self.runtime.page(self.name), (self.runtime.notices + packages.licenses()).encode()
        self.update()
        return page

    def resume(self):
        self.runtime = Runtime()
        self.arguments = self.runtime.arguments(self.work / "imports")

    def pause(self):
        """Ready to be kept in a file. `resume` goes on from there."""
        imports, written = self.module
        written.wait()
        self.module = imports, Finished(written.returncode)
        self.runtime = None

    def take_folder(self):
        """An empty folder for what the compiler writes. It stays with this process until that ends."""
        key = hashlib.sha256(str(self.source).encode()).hexdigest()[:16]
        for number in range(1000):
            self.work = build.cache_folder() / "hot/work" / f"{key}-{number}"
            self.work.mkdir(parents=True, exist_ok=True)
            self.lock = open(self.work / "lock", "w")
            try:
                fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                continue
            for path in self.work.iterdir():
                if path.name != "lock":
                    shutil.rmtree(path) if path.is_dir() else path.unlink()
            return

    def parts(self):
        """What a page needs, in this order."""
        return [part for part in (self.assets, self.library.part, self.app, self.patch, self.lines) if part]

    def next(self):
        self.count += 1
        return self.count

    def read_assets(self, modules):
        found = {path: path.stat().st_mtime_ns for folder in [self.source, *(module.folder for module in modules)]
                 if folder.is_dir() for path in folder.rglob("*")
                 if path.is_file() and path.suffix not in SKIPPED_ASSETS and not path.name.startswith(".")
                 and not build.SKIPPED.intersection(path.relative_to(folder).parts)}
        if found == self.others:
            return
        try:
            data = self.runtime.assets(self.source, modules)
        except (subprocess.CalledProcessError, ValueError, KeyError) as error:
            raise CompileError(f"The app's assets could not be read ({type(error).__name__}). "
                               "The output of the watch command says why.") from None
        if not self.assets or data != self.assets.data:
            self.assets = Part(self.next(), "assets", data)
        self.others = found

    def generated(self, files):
        try:
            return build.generated_sources(self.runtime.source, self.source, files, self.work / "generated")
        except subprocess.CalledProcessError as error:
            raise CompileError(f"{Path(error.cmd[0]).name} could not read the app's catalogs or data models. "
                               "The output of the watch command says why.") from None

    def parse(self, files):
        """Every file's declarations. A file is only read again once it has changed."""
        result = {}
        for name, path in files.items():
            data = build.read_source(path)
            kept = self.parsed.get(name)
            if not kept or kept[0] != data:
                copy = self.work / "read" / name
                copy.parent.mkdir(parents=True, exist_ok=True)
                copy.write_bytes(data)
                try:
                    kept = data, plan.parse(copy, TARGET)
                except SyntaxError as error:
                    raise CompileError(readable(str(error), self.work / "read")) from None
                self.parsed[name] = kept
            result[name] = kept[1]
        self.parsed = {name: self.parsed[name] for name in result}
        return result

    def app_texts(self):
        return {name: data for name, (data, _) in self.parsed.items()}

    def texts(self):
        """What counts in each file that was parsed last."""
        return {name: plan.code(data.decode()) for name, (data, _) in self.parsed.items()}

    def update(self):
        """Compile what changed. Afterwards `parts` has it. Returns why the app has to be opened again
        to load it, or None."""
        packages = Packages(self.source, build.swift_sources(self.source))
        # Where else an edit can be.
        self.folders = packages.folders()
        self.settings = flags_for(packages.settings)
        try:
            reason = self.update_to(packages.files, packages.modules)
        except CompileError as error:
            raise CompileError(str(error) + packages.why(str(error))) from None
        self.find_lines(packages.files)
        return reason

    def find_lines(self, files):
        """Where the page finds what its modules were compiled from: each file's path, how far its lines have
        moved since, and the marks of the lines that it has now. The compiler knows a file by its module and name."""
        folder, lines, marks = self.source if self.source.is_dir() else self.source.parent, {}, {}
        now = {item.module.name: (item.module.files, item.files) for item in self.library.latest}
        now[MODULE] = files, self.app_texts()
        packages = [(item.module.name, item.module.name, item.files) for item in self.library.compiled
                    if item.module.local and not item.module.is_c]
        for version, module, texts in packages + self.app_source + self.patch_source:
            paths, latest = now[module]
            for name, text in texts.items():
                # Not what Tether Preview wrote itself.
                if name in paths and name in latest and not paths[name].is_relative_to(self.work):
                    path, source = Path(os.path.relpath(paths[name], folder)).as_posix(), latest[name].decode()
                    if path not in marks:
                        marks[path] = plan.marked(*self.marks.get(path, ("", [], 0)), source)
                    lines[f"{version}/{name.name}"] = [path, plan.moved(text.decode(), source), plan.shifts(marks[path][1])]
        self.marks = marks
        data = json.dumps(lines, separators=(",", ":")).encode()
        if not self.lines or data != self.lines.data:
            self.lines = Part(self.next(), "lines", data)

    def update_to(self, files, modules):
        self.read_assets(modules)
        files |= self.generated(files)
        now = self.parse(files)
        texts = self.texts()
        found = read(self.runtime, modules, self.work)
        if self.latest is not None and texts == self.latest_texts and self.library.is_latest(found):
            return None
        try:
            if self.latest is None:
                raise plan.Whole("it is new")
            library, touched = self.library.edit(found, self.work)
        except (plan.Whole, CompileError):
            return self.compile_all(files, now, found)
        try:
            if plan.unseen(self.latest, now, self.latest_texts, texts):
                raise plan.Whole("something other than a declaration changed")
            changes, replaced = plan.patch(self.running, now, self.touched)
            # A module can hold code that is no longer in the source, so nothing to change is a change.
            if changes or library != self.library.changes:
                edited = {**({MODULE: (changes, now)} if changes else {}), **library}
                self.take_patch(self.compile_patch(edited), edited, found)
                self.touched |= replaced
            self.latest, self.latest_texts = now, texts
            reason = None
        except (plan.Whole, CompileError):
            # The whole app also has the last word on whether the source compiles.
            try:
                # A patch of a package has to compile before anything takes the place of what runs.
                edited = library and self.compile_changes(library)
                reason = self.compile_app(files, now)
                if library:
                    self.take_patch(edited, library, found)
            except (CompileError, plan.Whole):
                if not library:
                    raise
                # It may use something that is new in a package.
                return self.compile_all(files, now, found)
        self.library.changes, self.library.touched, self.library.latest = library, touched, found
        return reason

    def compile_all(self, files, now, found):
        """The app with its packages, for a page that is opened again. If either does not compile,
        everything stays as it is."""
        before = self.library, self.memory, self.table
        self.library = Library()
        try:
            objects = self.library.compile(self.runtime, found, self.arguments)
            if objects:
                try:
                    data = self.link(objects, first=True)
                except NoRoom:
                    raise CompileError("The app's packages are too large for the preview.") from None
                self.library.part = Part(self.next(), "library", data)
                self.library.symbols = read_module(data)[1]
                self.library.memory, self.library.table = self.memory, self.table
            return self.compile_app(files, now, "one of its packages changed" if self.app else None)
        except (CompileError, subprocess.CalledProcessError):
            self.library, self.memory, self.table = before
            raise

    # A patch

    def compile_patch(self, changes):
        """`changes` has, for the app and each package's module, what to replace and its declarations."""
        imports, written = self.module
        if written.wait():
            raise CompileError("The app's own module could not be written.")
        return self.compile_changes(changes, ["-I", str(imports)])

    def compile_changes(self, changes, imports=()):
        """Returns the number in their names, and one object file for each module, because each has settings of its own."""
        shutil.rmtree(self.work / "patch", ignore_errors=True)
        added = [item for made in changes.get(MODULE, [{}])[0].values() for _, item, replaces in made
                 if item.kind == "type" and item.node not in ("extension_decl", "protocol") and not item.generic
                 and not re.match(r"(\w+ )*(fileprivate|private)\b", item.head)]
        calls = "\n".join(f'        _tetherHotType("{item.path}", {item.path}.self)' for item in added)
        entry = ("import SwiftUI\n"
                 '@_expose(wasm, "tether_hot_register")\n@_cdecl("tether_hot_register")\n'
                 f"public nonisolated func __hotRegister{self.count}() {{\n    MainActor.assumeIsolated {{\n{calls}\n    }}\n}}\n")
        settings = {MODULE: self.settings, **{item.module.name: flags_for(item.module.settings) for item in self.library.compiled}}
        objects = []
        for module, (files, now) in changes.items():
            folder = self.work / "patch" / module
            folder.mkdir(parents=True)
            for name, text in plan.render(files, now, module, self.count).items():
                (folder / str(name).replace("/", "_")).write_text(text)
            if not objects:
                # The app's own module comes first.
                (folder / "TetherHotEntry.swift").write_text(entry)
            self.compile(["swiftc", "-frontend", "-c", "-module-name", f"{module}{self.count}", *self.arguments, *settings[module],
                          *self.library.imports, "-parse-as-library", *imports,
                          "-disable-previous-implementation-calls-in-dynamic-replacements",
                          *sorted(map(str, folder.glob("*.swift"))), "-o", str(folder / "app.o")], folder)
            objects.append(folder / "app.o")
        return self.count, objects

    def take_patch(self, made, changes, found):
        number, objects = made
        try:
            data = self.link(objects, self.app_symbols)
        except NoRoom as error:
            raise plan.Whole(str(error)) from None
        texts = {MODULE: self.app_texts(), **{item.module.name: item.files for item in found}}
        self.patch = Part(self.next(), "edit", data)
        self.patch_source = [(f"{module}{number}", module, {name: texts[module][name] for name in files})
                             for module, (files, _) in changes.items()]

    # The whole app

    def compile_app(self, files, now, reason=None):
        """Returns why the app has to be opened again for it, if it has to. There can be a `reason` already."""
        build.check_entry(files)
        try:
            objects, module = self.compile_version(files, now)
        except CompileError as error:
            if not self.registers or not self.is_added(str(error)):
                raise
            self.registers = False
            try:
                objects, module = self.compile_version(files, now)
            except CompileError:
                self.registers = True
                raise
        try:
            data, reason = self.link_app(objects, now, reason)
        except (CompileError, subprocess.CalledProcessError):
            module[1].wait()
            shutil.rmtree(module[0])
            raise
        # From here on this is the version that runs, and that a patch is for.
        self.module = module
        forget = plan.forgotten(self.latest, now) if self.latest and not reason else []
        self.app, self.patch, self.patch_source = Part(self.next(), "app", data, forget), None, []
        self.app_source = [(MODULE, MODULE, self.app_texts())]
        self.app_symbols = read_module(data)[1]
        self.running, self.touched = now, set()
        self.latest, self.latest_texts = now, self.texts()
        return reason

    def link_app(self, objects, now, reason):
        """Returns the module, and why the app has to be opened again for it, if it has to. When it
        cannot be linked, everything stays as it is for the version that runs."""
        if self.app and not reason:
            if plan.takes_over(now):
                try:
                    return self.link(objects), None
                except NoRoom as error:
                    reason = str(error)
            else:
                reason = "its delegate or main.swift only runs as it opens"
        try:
            data = self.link(objects, first=True)
        except NoRoom:
            raise CompileError("The app is too large for the preview.") from None
        self.starts += 1
        return data, reason

    def is_added(self, message):
        """Whether the compiler stopped at a line that `write` has added to the source."""
        lengths = {str(name): data.count(b"\n") + 1 for name, (data, _) in self.parsed.items()}
        return any(int(line) > lengths.get(name, 0) for name, line in re.findall(r"^(\S.*?):(\d+):\d+: error", message, re.M))

    def write(self, files, now):
        """The source with what each version adds to it, at the end so that lines keep their numbers.
        Only what differs is written, because the compiler goes by when a file was last changed."""
        texts = {}
        for index, name in enumerate(files):
            added = "" if name == Path("main.swift") else plan.register(now[name] if self.registers else [], index, name.name)
            texts[name] = self.parsed[name][0].decode() + added
        texts[Path("TetherHotEntry.swift")] = plan.entry(now)
        reached = plan.reached(self.compiled, now) if self.compiled else set()
        users = re.compile(r"\b(" + "|".join(map(re.escape, reached)) + r")\b") if reached else None
        folder = self.work / "source"
        for path in folder.rglob("*.swift"):
            if path.relative_to(folder) not in texts:
                path.unlink()
        for name, text in texts.items():
            path = folder / name
            if not path.is_file() or path.read_text() != text or (users and users.search(text)):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
        return [folder / name for name in sorted(texts)]

    def compile_version(self, files, now):
        """Returns the object files, and what `module` is once this version runs."""
        if self.module:
            self.module[1].wait()
        sources = self.write(files, now)
        objects = self.work / "objects"
        objects.mkdir(exist_ok=True)
        places = {str(path): objects / hashlib.sha256(str(path).encode()).hexdigest()[:16] for path in sources}
        outputs = {"": {"swift-dependencies": str(objects / "app.swiftdeps")}}
        for path, place in places.items():
            outputs[path] = {"object": f"{place}.o", "swift-dependencies": f"{place}.swiftdeps"}
        (self.work / "outputs.json").write_text(json.dumps(outputs))
        shared = ["-module-name", MODULE, *([] if Path("main.swift") in files else ["-parse-as-library"])]
        frontend = [part for flag in REPLACEABLE for part in ("-Xfrontend", flag)]
        arguments = [*self.arguments, *self.settings, *self.library.imports]
        # An older version's, or from a run that was stopped. The one that a kept engine knows stays
        # until a later run, because this one may be stopped too.
        for path in self.work.glob("module*"):
            if not self.module or path != self.module[0]:
                shutil.rmtree(path)
        # Nothing waits for the module until a patch needs it.
        imports = self.work / f"module{self.next()}"
        imports.mkdir()
        written = subprocess.Popen(
            ["swiftc", "-frontend", "-emit-module", *shared, *arguments, *REPLACEABLE,
             "-experimental-skip-non-inlinable-function-bodies-without-types", *map(str, sources),
             "-o", str(imports / f"{MODULE}.swiftmodule")], stderr=subprocess.DEVNULL)
        try:
            self.compile(["swiftc", "-c", "-incremental", "-enable-batch-mode", "-j", str(min(JOBS, os.cpu_count() or 1)),
                          "-output-file-map", str(self.work / "outputs.json"), *shared, *driver(arguments), *frontend,
                          *map(str, sources)], self.work / "source")
        except CompileError:
            written.wait()
            shutil.rmtree(imports)
            raise
        self.compiled = now
        return [Path(f"{place}.o") for place in places.values()], (imports, written)

    def compile(self, command, folder):
        made = subprocess.run(command, capture_output=True, text=True)
        if made.returncode:
            raise CompileError(readable(made.stderr + made.stdout, folder))

    def link(self, objects, symbols=frozenset(), first=False):
        """Link at a fixed address after everything the page already has, which is only the runtime and the
        packages for the `first` module. (`-shared` writes Swift's relative pointers wrong.) Every module has a stack
        of its own. `symbols` are what there is beside the runtime's and the packages'."""
        output = self.work / "app.wasm"
        before = self.library if self.library.part else self.runtime
        memory, table = (before.memory, before.table) if first else (self.memory, self.table)
        whole = not symbols
        subprocess.run(["wasm-ld", "--no-entry", "--experimental-pic", "--import-memory", "--import-table", "-s",
                        "--unresolved-symbols=import-dynamic", f"--global-base={memory}",
                        f"--table-base={table}", "-z", f"stack-size={1 << 20 if whole else 1 << 18}",
                        *(["--export-all"] if whole else ["--export=tether_hot_register"]),
                        "--export=__wasm_call_ctors", "--export=__wasm_apply_data_relocs",
                        *map(str, objects), str(self.runtime.start_object), "-o", str(output)],
                       check=True, capture_output=True)
        data = output.read_bytes()
        needs, _, memory, table = read_module(data)
        if (memory > self.runtime.memory + ROOM_PAGES * PAGE or table > self.runtime.table + ROOM_TABLE):
            raise NoRoom("there is no room for more code beside what is loaded")
        missing = needs - self.runtime.symbols - self.library.symbols - symbols - {"__stack_pointer"}
        if missing:
            raise CompileError("The app uses something that the preview does not have: " + ", ".join(sorted(missing)[:5]))
        self.memory, self.table = memory, table
        return data
