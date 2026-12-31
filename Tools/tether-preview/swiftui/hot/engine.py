"""Compile an edit to a SwiftUI app into a WebAssembly module that loads into the running app.

The first build is a normal one with three differences: every function can be replaced, every symbol
is exported, and the runtime is a copy with the changes in `RUNTIME_CHANGES`. After that an edit
becomes one of these:

- a patch: only the functions that changed, for the app that runs (`plan.patch`);
- a whole version: the app's module compiled again beside the runtime that is already loaded, which
  takes over from the version that runs and keeps its state (HotReload.swift);
- a restart: a new first build, for what a running page cannot take in.
"""

from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

import build
from hot import plan

HERE = Path(__file__).resolve().parent
TARGET = "wasm32-unknown-wasip1"
# Kept free for later modules after the first build's own memory and function table (hot.js).
ROOM_PAGES, ROOM_TABLE = 4096, 200_000
PAGE = 65536
JOBS = 4
REPLACEABLE = ["-enable-implicit-dynamic", "-enable-private-imports"]
SKIPPED_ASSETS = {".swift", ".md", ".txt"}

# In a copy of the pinned runtime: file, text, replacement. Each text has to be there exactly once
# unless a count is given.
CORE = "Sources/SwiftUIWebCore/"
RUNTIME_CHANGES = [
    # A body can change its type while its node, and so its state, stays.
    (CORE + "API/View.swift", "@MainActor @preconcurrency\npublic protocol View",
     "@_typeEraser(AnyView)\n@MainActor @preconcurrency\npublic protocol View", 1),
    # What a node shows and the storage it owns, to find both again in another version of the app.
    (CORE + "Runtime/ViewNode.swift", "    package var hasBeenPlaced = false\n",
     "    package var hasBeenPlaced = false\n    package var hotType: Any.Type?\n"
     "    package var hotStorage: DynamicPropertyStorage?\n    package var hotElement: AnyHashable?\n", 1),
    (CORE + "Runtime/DynamicPropertyFields.swift", "        let fields = shared.fields\n",
     "        node.hotType = Root.self\n        let fields = shared.fields\n", 1),
    (CORE + "Runtime/DynamicPropertyFields.swift",
     "        slot = storage\n        storage.install(fields, into: &root, node: node)\n",
     "        let made = slot == nil\n        slot = storage\n        storage.install(fields, into: &root, node: node)\n"
     "        storage.hotNames = fields.map(\\.name)\n        node.hotStorage = storage\n"
     "        if made { _HotReload.shared.restore(node) }\n", 1),
    (CORE + "Runtime/DynamicPropertyFields.swift", "    package var slots: [AnyObject?]\n",
     "    package var slots: [AnyObject?]\n    package var hotNames: [String] = []\n", 1),
    (CORE + "API/State.swift", "        didSet { invalidateNode() }\n    }\n",
     "        didSet { hotWritten = true; invalidateNode() }\n    }\n"
     "    package nonisolated(unsafe) var hotWritten = false\n", 1),
    (CORE + "Runtime/CollectionNodes.swift",
     "let node = Content._makeNode(_NodeContext(view: view.content(element),",
     "hotElement = AnyHashable(view.id(of: element))\n"
     "            let node = Content._makeNode(_NodeContext(view: view.content(element),", 3),
    (CORE + "Runtime/ScrollNodes.swift", "    package private(set) var contentOffset: CGPoint = .zero {",
     "    package var contentOffset: CGPoint = .zero {", 1),
    (CORE + "API/App.swift", "        appInstances[key] = (app, storage)\n        return app\n",
     "        _HotReload.shared.adopt(&app, on: appPropertyNode)\n"
     "        appInstances[key] = (app, storage)\n        return app\n", 1),
    (CORE + "Runtime/Runtime.swift", "    public init(environment: EnvironmentValues = EnvironmentValues()) {\n",
     "    public init(environment: EnvironmentValues = EnvironmentValues()) {\n"
     "        defer { _HotReload.shared.runtimes.append(_HotReload.Weak(runtime: self)) }\n", 1),
]


class Restart(Exception):
    """A running page cannot take the edit in."""


class CompileError(Exception):
    """The source does not compile. The app that runs is not affected."""


@dataclass
class Module:
    """One module for the page, with everything since the version it belongs to."""
    number: int
    data: bytes
    whole: bool
    forget: list = field(default_factory=list)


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


def number(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        value |= (byte & 0x7F) << shift
        at, shift = at + 1, shift + 7
        if byte < 0x80:
            return value, at


def read_module(data):
    """What a module needs and gives: (its imports' names, its exports' names, memory, table).

    Memory and table are the sizes it starts with, its own or the ones it asks for.
    """
    imports, exports, memory, table, at = set(), set(), 0, 0, 8

    def text(at):
        length, at = number(data, at)
        return data[at:at + length].decode(), at + length

    def limits(at):
        flags, at = number(data, at)
        least, at = number(data, at)
        if flags & 1:
            _, at = number(data, at)
        return least, at

    while at < len(data):
        section = data[at]
        size, at = number(data, at + 1)
        end = at + size
        if section in (2, 7):
            count, at = number(data, at)
            for _ in range(count):
                name, at = text(at)
                if section == 7:
                    exports.add(name)
                    _, at = number(data, at + 1)
                    continue
                where, (name, at) = name, text(at)
                kind, at = data[at], at + 1
                if kind == 0:
                    _, at = number(data, at)
                elif kind == 1:
                    table, at = limits(at + 1)
                elif kind == 2:
                    pages, at = limits(at)
                    memory = pages * PAGE
                else:
                    at += 2
                if kind == 0 or where != "env":
                    imports.add(name)
        elif section == 4:
            table, _ = limits(number(data, at)[1] + 1)
        elif section == 5:
            memory = limits(number(data, at)[1])[0] * PAGE
        at = end
    return imports, exports, memory, table


def runtime(cache):
    """A copy of the pinned runtime that can take new code while it runs."""
    pinned = build.fetch_runtime(cache)
    swift = (HERE / "HotReload.swift").read_bytes()
    key = hashlib.sha256(repr(RUNTIME_CHANGES).encode() + swift).hexdigest()[:16]
    copy = cache / "hot/runtime"
    done = copy / ".git/tether-hot"
    if done.is_file() and done.read_text() == key:
        return copy
    if not copy.exists():
        copy.parent.mkdir(parents=True, exist_ok=True)
        build.run("git", "clone", "--quiet", str(pinned), str(copy))
    texts = {}
    for name, old, new, count in RUNTIME_CHANGES:
        text = texts.get(name) or (pinned / name).read_text()
        if text.count(old) != count:
            raise ValueError(f"{name} of the pinned runtime is not what hot reload expects.")
        texts[name] = text.replace(old, new)
    texts[CORE + "Hot/HotReload.swift"] = swift.decode()
    for name, text in texts.items():
        # Only a file that differs, so that only what depends on it is compiled again.
        if not (copy / name).is_file() or (copy / name).read_text() != text:
            (copy / name).parent.mkdir(exist_ok=True)
            (copy / name).write_text(text)
    done.write_text(key)
    return copy


class Engine:
    def __init__(self, source, name=None):
        self.source = source.resolve(strict=True)
        self.name = name or self.source.stem
        cache = build.cache_folder()
        key = hashlib.sha256(f"{self.source}\n{build.RUNTIME_COMMIT}".encode()).hexdigest()[:16]
        self.project, self.work = cache / "hot/apps" / key, cache / "hot/work" / key
        self.count = 0
        # Whether shared values and types are registered. Not if the lines for it do not compile.
        self.registers = True

    def reset(self, reason="the last build failed"):
        """The next edit starts from scratch."""
        self.latest = self.running = None
        self.reason = reason

    def explain(self):
        """Why the source does not compile, or None if it does."""
        try:
            files = build.swift_sources(self.source)
            self.compile_version(files, self.parse(files))
        except CompileError as error:
            return str(error)

    # The first build

    def start(self):
        """Build the app from scratch. Returns its page and its licenses."""
        try:
            return self.build()
        except subprocess.CalledProcessError:
            if not self.registers:
                raise
            # Tell a mistake in the app from one in the lines that are added to it.
            self.registers = False
            try:
                return self.build()
            except subprocess.CalledProcessError:
                self.registers = True
                raise

    def build(self):
        files = build.swift_sources(self.source)
        build.check_entry(files)
        build.check_tools()
        # Before anything is read, so that a change during the build counts as one after it.
        others = self.other_files()
        self.parsed = {}
        now = self.parse(files)
        self.runtime = runtime(build.cache_folder())
        shutil.rmtree(self.work, ignore_errors=True)
        self.work.mkdir(parents=True)
        self.write(files, now, self.work / "source")
        copies = {p.relative_to(self.work / "source"): p for p in (self.work / "source").rglob("*.swift")}
        build.sync(copies, self.project / "Sources/PreviewApp")
        self.traits = build.needed_traits(self.runtime, self.source)
        settings = json.dumps([part for flag in REPLACEABLE for part in ("-Xfrontend", flag)])
        link = "".join(f', "-Xlinker", "{flag}"' for flag in
                       ("--export-all", "--export-table", "--growable-table", "--export=__stack_pointer"))
        manifest = (build.manifest(self.runtime, self.traits)
                    .replace("[.swiftLanguageMode(.v5)]", f"[.swiftLanguageMode(.v5), .unsafeFlags({settings})]")
                    .replace('"stack-size=4194304"', '"stack-size=4194304"' + link))
        package = self.project / "Package.swift"
        if not package.is_file() or package.read_text() != manifest:
            package.write_text(manifest)
        output = build.compile_app(self.runtime, self.project, True)
        wasm = build.strip((output / "PreviewApp.wasm").read_bytes())
        with tempfile.TemporaryDirectory() as work:
            assets = build.read_assets(self.runtime, self.source, Path(work))
        notices = build.licenses(self.runtime, self.project)
        page = build.page(self.name, build.bundle_script(output, hot=True), wasm, assets, notices, level=1)
        _, self.symbols, self.memory, self.table = read_module(wasm)
        self.room = self.memory + ROOM_PAGES * PAGE, self.table + ROOM_TABLE
        self.others = others
        self.arguments = self.compiler_arguments()
        self.whole = self.patch = None
        self.runs(now, "PreviewApp", set())
        return page, notices.encode()

    def runs(self, source, module, symbols):
        """`source` is what the app runs from now on, as `module`."""
        self.running, self.module, self.module_symbols = source, module, symbols
        self.latest, self.latest_texts, self.touched = source, self.texts(), set()

    def compiler_arguments(self):
        out = self.project / ".build/wasm/out"
        found = subprocess.run(["swift", "sdk", "configure", build.SDK, TARGET, "--show-configuration"],
                               capture_output=True, text=True, check=True).stdout
        paths = dict(re.findall(r"^(\w+): (.+)$", found, re.M))
        resources = Path(paths["swiftStaticResourcesPath"])
        self.start_object = resources / "wasi/wasm32/swiftrt.o"
        maps = sorted((self.project / ".build/wasm/checkouts").glob("*/Sources/*/include/module.modulemap"))
        maps += [p for p in sorted(self.runtime.rglob("include/module.modulemap")) if ".build" not in p.parts]
        maps += sorted((out / "Intermediates.noindex").glob("GeneratedModuleMaps-web*/WebObjCBlocks.modulemap"))
        macros = next((out / "Products").glob("Debug*/SwiftUIWebMacros"))
        plugins = Path(shutil.which("swiftc")).resolve().parents[1] / "lib/swift/host/plugins"
        return ["-target", TARGET, "-sdk", paths["sdkRootPath"], "-resource-dir", str(resources),
                "-I", str(out / "Products/Debug-webassembly-wasm32"),
                "-I", str(next((out / "Intermediates.noindex/PreviewApp.build").glob(
                    "Debug-web*/PreviewApp-p.build/Objects-normal/wasm32/Modules"))),
                "-I", str(self.work), "-swift-version", "5", "-Onone", "-parse-as-library", "-suppress-warnings",
                "-module-cache-path", str(self.project / "modules"),
                "-plugin-path", str(plugins), "-load-plugin-executable", f"{macros}#SwiftUIWebMacros",
                *(part for path in maps for part in ("-Xcc", f"-fmodule-map-file={path}"))]

    def other_files(self):
        """The app's assets and other resources, which only a restart brings in."""
        if self.source.is_file():
            return {}
        return {path: path.stat().st_mtime_ns for path in self.source.rglob("*")
                if path.is_file() and path.suffix not in SKIPPED_ASSETS and not path.name.startswith(".")
                and not build.SKIPPED.intersection(path.relative_to(self.source).parts)}

    # Edits

    def parse(self, files):
        """Every file's declarations. A file is only read again once it has changed."""
        result = {}
        for name, path in files.items():
            data = path.read_bytes()
            kept = self.parsed.get(name)
            if not kept or kept[0] != data:
                try:
                    kept = data, plan.parse(path, TARGET)
                except SyntaxError as error:
                    raise CompileError(readable(str(error), path.parent)) from None
                self.parsed[name] = kept
            result[name] = kept[1]
        self.parsed = {name: self.parsed[name] for name in result}
        return result

    def texts(self):
        """What counts in each file that was parsed last."""
        return {name: plan.code(data.decode()) for name, (data, _) in self.parsed.items()}

    def write(self, files, now, folder):
        """The source with what each version adds to it, at the end so that lines keep their numbers."""
        folder.mkdir(parents=True)
        for index, (name, path) in enumerate(files.items()):
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            added = plan.register(now[name] if self.registers else [], index)
            text = path.read_text() + ("" if name == Path("main.swift") else added)
            (folder / name).write_text(text)
        if Path("main.swift") not in files:
            (folder / "TetherHotEntry.swift").write_text(plan.entry(now))

    def update(self):
        """Compile what changed. Returns the module for a page that has the version before, or None."""
        if self.running is None:
            raise Restart(self.reason)
        files = build.swift_sources(self.source)
        now = self.parse(files)
        if self.other_files() != self.others:
            raise Restart("an asset or resource changed")
        try:
            texts = self.texts()
            if plan.unseen(self.latest, now, self.latest_texts, texts):
                raise plan.Whole("something other than a declaration changed")
            if now == self.latest:
                return None
            changes, replaced = plan.patch(self.running, now, self.touched)
            made = self.compile_patch(changes, now) if changes else None
            # A module can hold code that is no longer in the source, so nothing to change is a change.
            self.touched |= replaced
            self.patch = Module(self.count, made, False) if made else self.patch
            self.latest, self.latest_texts = now, texts
            return self.patch if made else None
        except (plan.Whole, CompileError):
            # A whole version also has the last word on whether the source compiles.
            return self.compile_whole(files, now)

    def compile_patch(self, changes, now):
        folder, module = self.next_folder()
        for name, text in plan.render(changes, now, self.module, self.count).items():
            (folder / str(name).replace("/", "_")).write_text(text)
        added = [item for made in changes.values() for _, item, replaces in made
                 if item.kind == "type" and item.node not in ("extension_decl", "protocol") and not item.generic
                 and not re.match(r"(\w+ )*(fileprivate|private)\b", item.head)]
        calls = "\n".join(f'        _tetherHotType("{item.path}", {item.path}.self)' for item in added)
        (folder / "TetherHotEntry.swift").write_text(
            "import SwiftUI\n"
            '@_expose(wasm, "tether_hot_register")\n@_cdecl("tether_hot_register")\n'
            f"public func __hotRegister{self.count}() {{\n    MainActor.assumeIsolated {{\n{calls}\n    }}\n}}\n")
        self.compile(folder, module, ["-disable-previous-implementation-calls-in-dynamic-replacements"],
                     [["-c", *sorted(map(str, folder.glob("*.swift"))), "-o", str(folder / "app.o")]])
        return self.link(folder, False)

    def compile_whole(self, files, now):
        if Path("main.swift") in files or not any(i.main for items in now.values() for i in plan.flat(items)):
            raise Restart("the app has no @main App")
        if any("ApplicationDelegateAdaptor" in path.read_text() for path in files.values()):
            raise Restart("the app has an application delegate")
        if build.needed_traits(self.runtime, self.source) != self.traits:
            raise Restart("the app needs another part of the runtime")
        build.check_entry(files)
        try:
            folder, module = self.compile_version(files, now)
        except CompileError:
            if not self.registers:
                raise
            # As in `start`.
            self.registers = False
            try:
                folder, module = self.compile_version(files, now)
            except CompileError:
                self.registers = True
                raise
        made = Module(self.count, self.link(folder, True), True, plan.forgotten(self.latest, now))
        self.whole, self.patch = made, None
        self.runs(now, module, read_module(made.data)[1])
        return made

    def compile_version(self, files, now):
        folder, module = self.next_folder()
        self.write(files, now, folder / "source")
        sources = sorted(map(str, (folder / "source").rglob("*.swift")))
        jobs = max(1, min(JOBS, os.cpu_count() or 1, len(sources)))
        commands = [["-emit-module", *sources, "-o", str(self.work / f"{module}.swiftmodule"),
                     "-experimental-skip-non-inlinable-function-bodies-without-types"]]
        for job in range(jobs):
            mine = sources[job::jobs]
            commands.append(["-c", *(part for path in sources
                                     for part in (["-primary-file", path] if path in mine else [path])),
                             *(part for index, _ in enumerate(mine)
                               for part in ("-o", str(folder / f"{job}-{index}.o")))])
        self.compile(folder / "source", module, REPLACEABLE, commands)
        return folder, module

    def next_folder(self):
        for used in self.work.glob("PreviewApp*"):
            if used.is_dir():
                shutil.rmtree(used)
        self.count += 1
        module = f"PreviewApp{self.count}"
        folder = self.work / module
        folder.mkdir()
        return folder, module

    def compile(self, source, module, options, commands):
        """Run the compiler once for each command, all at the same time."""
        base = ["swiftc", "-frontend", "-module-name", module, *self.arguments, *options]
        started = [subprocess.Popen([*base, *command], stderr=subprocess.PIPE, text=True) for command in commands]
        with ThreadPoolExecutor(len(started)) as pool:
            outputs = list(pool.map(lambda process: process.communicate()[1], started))
        failed = [output for process, output in zip(started, outputs) if process.returncode]
        if failed:
            # The first command only checks declarations, so another one says more.
            raise CompileError(readable(failed[-1], source))

    def link(self, folder, whole):
        """Link at a fixed address after everything the page already has. (`-shared` writes Swift's
        relative pointers wrong.) A module gets a stack of its own for its start."""
        output = folder / "app.wasm"
        subprocess.run(["wasm-ld", "--no-entry", "--experimental-pic", "--import-memory", "--import-table", "-s",
                        "--unresolved-symbols=import-dynamic", f"--global-base={self.memory}",
                        f"--table-base={self.table}", "-z", "stack-size=1048576",
                        *(["--export-all"] if whole else ["--export=tether_hot_register"]),
                        "--export=__wasm_call_ctors", "--export=__wasm_apply_data_relocs",
                        *sorted(map(str, folder.glob("*.o"))), str(self.start_object), "-o", str(output)],
                       check=True, capture_output=True)
        data = output.read_bytes()
        needs, _, memory, table = read_module(data)
        if memory > self.room[0] or table > self.room[1]:
            raise Restart("the page has no room for more code")
        missing = needs - self.symbols - (set() if whole else self.module_symbols) - {"__stack_pointer"}
        if missing:
            raise Restart("the app uses a part of the runtime it did not use before")
        self.memory, self.table = memory, table
        return data

    def modules(self):
        """What a page that has just loaded the first build needs."""
        return [module for module in (self.whole, self.patch) if module]
