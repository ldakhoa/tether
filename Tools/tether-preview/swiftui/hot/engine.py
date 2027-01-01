"""Compile a SwiftUI app, and then each edit to it, into WebAssembly modules for the page that shows it.

The page has the runtime and no app (runtime.py). An app is one module, which the page loads and
starts. After that an edit becomes one of these:

- a patch: only the functions that changed, for the app that runs (`plan.patch`);
- a whole version: the app's module again, which takes over from the one that runs and keeps its
  state (HotReload.swift). Only the files that the edit affects are compiled;
- new assets, which the app that runs reads again.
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
from hot import plan
from hot.runtime import PAGE, TARGET, Runtime, read_module

# Kept free for modules after the runtime's own memory and function table (hot.js).
ROOM_PAGES, ROOM_TABLE = 2048, 200_000
JOBS = 4
MODULE = "PreviewApp"
REPLACEABLE = ["-enable-implicit-dynamic", "-enable-private-imports"]
SKIPPED_ASSETS = {".swift", ".md", ".txt"}


class CompileError(Exception):
    """The source does not compile. The app that runs is not affected."""


class NoRoom(Exception):
    """The page has no room for more code."""


@dataclass
class Part:
    """One thing for the page to load. With the parts before it, it makes the current app."""
    number: int
    kind: str  # assets, app (the whole app) or edit (a patch, with everything since the app it is for)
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
        self.parsed, self.assets, self.app, self.patch = {}, None, None, None
        self.others = self.latest = self.compiled = None
        # The running version as a module that a patch imports: the folder it is in, and the compiler
        # that may still be writing it.
        self.module = None
        # Whether shared values and types are registered. Not if the lines for it do not compile.
        self.registers = True

    def start(self):
        """Compile the app for the first time. Returns the page to load it into, and its licenses."""
        files = build.swift_sources(self.source)
        build.check_entry(files)
        build.check_tools()
        if not self.work:
            self.take_folder()
        self.resume()
        page = self.runtime.page(self.name), self.runtime.notices.encode()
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
        return [part for part in (self.assets, self.app, self.patch) if part]

    def next(self):
        self.count += 1
        return self.count

    def read_assets(self):
        found = {} if self.source.is_file() else {
            path: path.stat().st_mtime_ns for path in self.source.rglob("*")
            if path.is_file() and path.suffix not in SKIPPED_ASSETS and not path.name.startswith(".")
            and not build.SKIPPED.intersection(path.relative_to(self.source).parts)}
        if found == self.others:
            return
        try:
            data = self.runtime.assets(self.source)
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

    def texts(self):
        """What counts in each file that was parsed last."""
        return {name: plan.code(data.decode()) for name, (data, _) in self.parsed.items()}

    def update(self):
        """Compile what changed. Afterwards `parts` has it. Returns why the app has to be opened again
        to load it, or None."""
        self.read_assets()
        files = build.swift_sources(self.source)
        files |= self.generated(files)
        now = self.parse(files)
        texts = self.texts()
        if self.latest is not None and texts == self.latest_texts:
            return None
        try:
            if self.latest is None or plan.unseen(self.latest, now, self.latest_texts, texts):
                raise plan.Whole("something other than a declaration changed")
            if now == self.latest:
                return None
            changes, replaced = plan.patch(self.running, now, self.touched)
            # A module can hold code that is no longer in the source, so nothing to change is a change.
            if changes:
                self.patch = Part(self.next(), "edit", self.compile_patch(changes, now))
                self.touched |= replaced
            self.latest, self.latest_texts = now, texts
            return None
        except (plan.Whole, CompileError):
            # The whole app also has the last word on whether the source compiles.
            return self.compile_app(files, now)

    # A patch

    def compile_patch(self, changes, now):
        imports, written = self.module
        if written.wait():
            raise CompileError("The app's own module could not be written.")
        folder = self.work / "patch"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir()
        module = f"{MODULE}{self.count}"
        for name, text in plan.render(changes, now, MODULE, self.count).items():
            (folder / str(name).replace("/", "_")).write_text(text)
        added = [item for made in changes.values() for _, item, replaces in made
                 if item.kind == "type" and item.node not in ("extension_decl", "protocol") and not item.generic
                 and not re.match(r"(\w+ )*(fileprivate|private)\b", item.head)]
        calls = "\n".join(f'        _tetherHotType("{item.path}", {item.path}.self)' for item in added)
        (folder / "TetherHotEntry.swift").write_text(
            "import SwiftUI\n"
            '@_expose(wasm, "tether_hot_register")\n@_cdecl("tether_hot_register")\n'
            f"public func __hotRegister{self.count}() {{\n    MainActor.assumeIsolated {{\n{calls}\n    }}\n}}\n")
        self.compile(["swiftc", "-frontend", "-c", "-module-name", module, *self.arguments, "-parse-as-library",
                      "-I", str(imports), "-disable-previous-implementation-calls-in-dynamic-replacements",
                      *sorted(map(str, folder.glob("*.swift"))), "-o", str(folder / "app.o")], folder)
        try:
            return self.link([folder / "app.o"], self.app_symbols)
        except NoRoom as error:
            raise plan.Whole(str(error)) from None

    # The whole app

    def compile_app(self, files, now):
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
            data, reason = self.link_app(objects, now)
        except (CompileError, subprocess.CalledProcessError):
            module[1].wait()
            shutil.rmtree(module[0])
            raise
        # From here on this is the version that runs, and that a patch is for.
        self.module = module
        forget = plan.forgotten(self.latest, now) if self.latest and not reason else []
        self.app, self.patch = Part(self.next(), "app", data, forget), None
        self.app_symbols = read_module(data)[1]
        self.running, self.touched = now, set()
        self.latest, self.latest_texts = now, self.texts()
        return reason

    def link_app(self, objects, now):
        """Returns the module, and why the app has to be opened again for it, if it has to. When it
        cannot be linked, everything stays as it is for the version that runs."""
        reason = None
        if self.app:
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
            added = "" if name == Path("main.swift") else plan.register(now[name] if self.registers else [], index)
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
        arguments, parts = [], iter(self.arguments)
        for part in parts:
            # The driver has no use for plugins itself.
            arguments += ["-Xfrontend", part, "-Xfrontend", next(parts)] if "-plugin-" in part else [part]
        # An older version's, or from a run that was stopped. The one that a kept engine knows stays
        # until a later run, because this one may be stopped too.
        for path in self.work.glob("module*"):
            if not self.module or path != self.module[0]:
                shutil.rmtree(path)
        # Nothing waits for the module until a patch needs it.
        imports = self.work / f"module{self.next()}"
        imports.mkdir()
        written = subprocess.Popen(
            ["swiftc", "-frontend", "-emit-module", *shared, *self.arguments, *REPLACEABLE,
             "-experimental-skip-non-inlinable-function-bodies-without-types", *map(str, sources),
             "-o", str(imports / f"{MODULE}.swiftmodule")], stderr=subprocess.DEVNULL)
        try:
            self.compile(["swiftc", "-c", "-incremental", "-enable-batch-mode", "-j", str(min(JOBS, os.cpu_count() or 1)),
                          "-output-file-map", str(self.work / "outputs.json"), *shared, *arguments, *frontend,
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
        """Link at a fixed address after everything the page already has, which is only the runtime for
        the `first` module. (`-shared` writes Swift's relative pointers wrong.) Every module has a stack
        of its own. `symbols` are what there is beside the runtime's."""
        output = self.work / "app.wasm"
        memory, table = (self.runtime.memory, self.runtime.table) if first else (self.memory, self.table)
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
        missing = needs - self.runtime.symbols - symbols - {"__stack_pointer"}
        if missing:
            raise CompileError("The app uses something that the preview does not have: " + ", ".join(sorted(missing)[:5]))
        self.memory, self.table = memory, table
        return data
