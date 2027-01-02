"""The runtime that every watched app shares: SwiftUI's stand-in, built once, in a page without an app.

An app then only has to be compiled itself. engine.py turns it into a WebAssembly module that loads
into this page, so nothing here is built again for another app, an edit or an asset. To let any app
load, the build has every optional part of the runtime and exports every symbol, also of the parts
of Swift's own libraries that the runtime does not use.
"""

import base64
from contextlib import contextmanager
import fcntl
import gzip
import hashlib
import json
import lzma
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

import build
from hot.plan import LANGUAGE

HERE = Path(__file__).resolve().parent
TARGET = "wasm32-unknown-wasip1"
PAGE = 65536
# Swift's libraries that an app can use without the runtime using them.
LIBRARIES = ("swiftCore", "swift_Concurrency", "swift_StringProcessing", "swift_RegexParser", "swiftRegexBuilder",
             "swiftObservation", "swiftSynchronization", "swiftSwiftOnoneSupport", "swiftWASILibc",
             "swift_Builtin_float", "swift_Volatile", "FoundationEssentials")
OPTIMIZED = ("-Xswiftc", "-Osize")
# What is kept of the build: its place there, and in the kit.
KIT = {"out/Products/Debug-webassembly-wasm32/*.swiftmodule": "modules",
       "out/Products/Debug*/[!B]*Macros": "macros",  # not BridgeJSMacros, which apps have no use for
       "out/Intermediates.noindex/GeneratedModuleMaps-web*/WebObjCBlocks.modulemap": "maps",
       "checkouts/JavaScriptKit/Sources": "JavaScriptKit",
       "checkouts/JavaScriptKit/LICENSE": "JavaScriptKit",
       "checkouts/swift-syntax/LICENSE.txt": "macros-license",  # of what is in the macros
       "checkouts/swift-toolchain-sqlite/Sources/CSQLite/include": "SQLite",
       "plugins/PackageToJS/outputs/Package/*": "package"}
# The runtime's own additions, which are in this folder.
ADDED = ("Sources/SwiftUIWebCore/Hot/HotReload.swift", "Sources/SwiftUIWebCore/Hot/HotCode.swift",
         "Sources/SwiftUI/Hot/HotPreviews.swift",
         "Packages/WebGraphics/Sources/WebGraphicsCanvas/HotAssets.swift")
# The same build, made by .github/workflows/tether-preview-runtime.yml: where it is, which one it is, and
# the SHA-256 of the file for each kind of computer.
READY = HERE / "ready.json"
SOURCE = "@source@"  # stands for the folder of the runtime's source in that file
COMPUTER = f"{sys.platform}-{platform.machine()}"
STUB = "import Combine\nimport Foundation\nimport SwiftUI\nimport SwiftUIWebCanvas\n"

# In a copy of the pinned runtime: file, text, replacement. Each text has to be there exactly once
# unless a count is given.
CORE = "Sources/SwiftUIWebCore/"
HOSTING = "Sources/SwiftUIWebUIKit/UIHostingController.swift"
CANVAS = "Packages/WebGraphics/Sources/WebGraphicsCanvas/CanvasHost.swift"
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
    # Which line of the source each node's view comes from (HotCode.swift). An app's module has a
    # `buildExpression` of its own, which the compiler takes before this one.
    (CORE + "API/ViewBuilder.swift", "    @inlinable\n    public static func buildExpression<",
     "    @inlinable @_disfavoredOverload\n    public static func buildExpression<", 1),
    (CORE + "Runtime/ViewNode.swift", "    package var hasBeenPlaced = false\n",
     "    package var hasBeenPlaced = false\n    package var hotExpression: _HotExpression?\n"
     "    package var hotExpressions, hotSource: _HotExpressions?\n", 1),
    (CORE + "Runtime/ViewNode.swift",
     "        didSet { if _valuesDiffer(oldValue, view) { invalidateSizeMemosUpward() } }\n    }\n",
     "        didSet {\n            takeExpression(of: view)\n"
     "            if _valuesDiffer(oldValue, view) { invalidateSizeMemosUpward() }\n        }\n    }\n", 1),
    (CORE + "Runtime/ViewNode.swift",
     "        self.view = view\n        super.init(parent: parent, runtime: runtime, environment: environment)\n",
     "        self.view = view\n        super.init(parent: parent, runtime: runtime, environment: environment)\n"
     "        takeExpression(of: view)\n", 1),
    (HOSTING, "@MainActor\nfinal class _UIHostingView<Content: View>: UIView {",
     "@MainActor\npackage protocol _HotHosting: UIView { var runtime: Runtime { get } }\n\n"
     "@MainActor\nfinal class _UIHostingView<Content: View>: UIView, _HotHosting {", 1),
    # The host reads the page's assets again (HotAssets.swift).
    (CANVAS, "        scene.assetCatalog = Self.assetCatalog(from: window.__swiftuiwebAssets)\n",
     "        scene.assetCatalog = Self.assetCatalog(from: window.__swiftuiwebAssets)\n        Self.current = self\n", 1),
    (CANVAS, "    private func loadFonts(", "    func loadFonts(", 1),
]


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


def archive_symbols(path):
    """The names that a static library defines, from the index at its start."""
    data = path.read_bytes()
    if data[:8] != b"!<arch>\n" or data[8:24].rstrip() != b"/":
        raise ValueError(f"{path.name} has no index of its symbols.")
    body = data[68:68 + int(data[56:66])]
    count = int.from_bytes(body[:4], "big")
    names = body[4 + 4 * count:].split(b"\0")[:count]
    # Names with a space are the compiler's own, and are not visible outside their file.
    return {name.decode() for name in names if b" " not in name}


def patched(cache):
    """A copy of the pinned runtime with the patch that every app gets and the changes above."""
    pinned = build.fetch_runtime(cache)
    texts = build.patched_files(pinned)
    for name, old, new, count in RUNTIME_CHANGES:
        text = texts.get(name) or (pinned / name).read_text()
        if text.count(old) != count:
            raise ValueError(f"{name} of the pinned runtime is not what hot reload expects.")
        texts[name] = text.replace(old, new)
    texts.update({name: (HERE / Path(name).name).read_text() for name in ADDED})
    # Another commit needs a copy of its own, and so does another list of files to change.
    names = repr((build.RUNTIME_COMMIT, sorted(texts))).encode()
    return build.copy_runtime(pinned, cache / "hot" / f"runtime-{hashlib.sha256(names).hexdigest()[:16]}", texts)


@contextmanager
def alone(folder):
    """Two apps that are opened together wait for one build."""
    folder.mkdir(parents=True, exist_ok=True)
    with open(folder / "lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


class Runtime:
    """The shared build, and what it takes to compile and link against it."""

    def __init__(self):
        cache = build.cache_folder()
        self.folder = cache / "hot"
        self.kit = self.folder / "kit"
        added = [(HERE / Path(name).name).read_text() for name in ADDED]
        # Which build this is. Code that is linked for one does not fit another. `patched` names its
        # copy after some of the same, so the kit never points into an older one.
        self.key = hashlib.sha256(repr((build.RUNTIME_COMMIT, build.RUNTIME_PATCH.read_text(),
                                        build.manifest(Path(), build.TRAITS, build.FRAMEWORKS), build.SDK, RUNTIME_CHANGES,
                                        added, LIBRARIES, OPTIMIZED, STUB, KIT)).encode()).hexdigest()
        with alone(self.folder):
            self.source = patched(cache)
            found = subprocess.run(["swift", "sdk", "configure", build.SDK, TARGET, "--show-configuration"],
                                   capture_output=True, text=True, check=True).stdout
            self.paths = dict(re.findall(r"^(\w+): (.+)$", found, re.M))
            self.resources = Path(self.paths["swiftStaticResourcesPath"])
            done = self.kit / "key"
            if not done.is_file() or done.read_text() != self.key:
                if not self.download():
                    self.build()
                done.write_text(self.key)
            self.link_libraries()
        self.notices = (self.kit / "licenses.txt").read_text()
        self.start_object = self.resources / "wasi/wasm32/swiftrt.o"
        sizes = json.loads((self.kit / "sizes.json").read_text())
        self.memory, self.table = sizes["memory"], sizes["table"]
        self.symbols = set((self.kit / "symbols.txt").read_text().split("\n"))

    def build(self):
        print("Building the runtime that all your apps share. This takes a few minutes, and only happens once.",
              file=sys.stderr, flush=True)
        project = self.folder / "project"
        build.sync({}, project / "Sources/PreviewApp")
        (project / "Sources/PreviewApp/main.swift").write_text(STUB)
        needed = project / "needed.txt"
        archives = [self.resources / f"wasi/lib{name}.a" for name in LIBRARIES]
        archives += [Path(self.paths["sdkRootPath"]) / "lib/wasm32-wasip1/libc.a",
                     self.resources / "clang/lib/wasip1/libclang_rt.builtins-wasm32.a"]
        names = sorted(set().union(*map(archive_symbols, archives)))
        needed.write_text("".join(f"-Xlinker\n--undefined={name}\n" for name in names))
        flags = [f"-l{name}" for name in LIBRARIES] + [f"@{needed}"]
        for flag in ("--export-all", "--export-table", "--growable-table", "--export=__stack_pointer"):
            flags += ["-Xlinker", flag]
        (project / "Package.swift").write_text(build.manifest(self.source, build.TRAITS, build.FRAMEWORKS).replace(
            '"stack-size=4194304"', '"stack-size=4194304", ' + ", ".join(map(json.dumps, flags))))
        # A debug build, which leaves out nothing that an app could use, but optimized: a page of two
        # thirds the size that also draws faster.
        output = build.compile_app(self.source, project, True, OPTIMIZED)
        wasm = build.strip((output / "PreviewApp.wasm").read_bytes())
        _, symbols, memory, table = read_module(wasm)
        # Only what compiling an app needs is kept. The rest is more than a gigabyte.
        self.clear()
        for pattern, place in KIT.items():
            for path in (project / ".build/wasm").glob(pattern):
                target = self.kit / place / path.name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.move(path, target)
        (self.kit / "package/PreviewApp.wasm").unlink()
        (self.kit / "wasm.txt").write_text(build.pack(wasm, 6))
        (self.kit / "symbols.txt").write_text("\n".join(symbols))
        (self.kit / "sizes.json").write_text(json.dumps(dict(memory=memory, table=table)))
        (self.kit / "licenses.txt").write_text(build.licenses(self.source, self.kit / "JavaScriptKit/LICENSE"))
        if sys.platform == "linux" and shutil.which("strip"):
            subprocess.run(["strip", *map(str, self.macros())], check=True)
        shutil.rmtree(project)

    def clear(self):
        shutil.rmtree(self.kit, ignore_errors=True)
        # Compiled for an earlier one (library.py).
        shutil.rmtree(self.folder / "packages", ignore_errors=True)

    def macros(self):
        return sorted((self.kit / "macros").glob("*Macros"))

    def download(self):
        """Take the build that Tether publishes, if there is one of this version for this computer."""
        ready, name = json.loads(READY.read_text()), f"{COMPUTER}.tar.xz"
        if ready.get("key") != self.key or name not in ready["files"] or os.environ.get("TETHER_PREVIEW_BUILD_RUNTIME"):
            return False
        print("Getting the runtime that all your apps share.", file=sys.stderr, flush=True)
        with tempfile.TemporaryDirectory(dir=self.folder) as work:
            file = Path(work) / name
            # curl knows the computer's proxy and certificates.
            found = subprocess.run(["curl", "-fsSL", "--retry", "2", "--connect-timeout", "20", "-o", str(file), f"{ready['url']}/{name}"],
                                   stderr=subprocess.PIPE, text=True)
            if found.returncode:
                print(f"It could not be downloaded, so it is built here. {found.stderr.strip()}", file=sys.stderr)
                return False
            if hashlib.sha256(file.read_bytes()).hexdigest() != ready["files"][name]:
                print("The download is not the file that Tether expects, so the runtime is built here.", file=sys.stderr)
                return False
            self.unpack(file)
        return True

    def unpack(self, file):
        self.clear()
        with tarfile.open(file) as packed:
            packed.extractall(self.kit, filter="data")
        for path in (self.kit / "maps").iterdir():
            path.write_text(path.read_text().replace(SOURCE, str(self.source)))

    def pack(self, folder):
        """Write the build as a file for other computers of this kind. Returns the line for it in `READY`."""
        folder.mkdir(parents=True, exist_ok=True)
        file = folder / f"{COMPUTER}.tar.xz"

        def member(item):
            item.uid = item.gid = item.mtime = 0
            item.uname = item.gname = ""
            # What belongs to this computer.
            return None if item.issym() or item.name == "key" else item

        with tempfile.TemporaryDirectory() as work:
            maps = Path(work) / "maps"
            maps.mkdir()
            for path in (self.kit / "maps").iterdir():
                (maps / path.name).write_text(path.read_text().replace(str(self.source), SOURCE))
            # The macros are programs that share most of their code, so it looks back over all of them.
            filters = [{"id": lzma.FILTER_LZMA2, "preset": 6, "dict_size": 128 << 20}]
            with lzma.open(file, "wb", filters=filters) as packed, tarfile.open(fileobj=packed, mode="w") as archive:
                for path in sorted(self.kit.iterdir()):
                    archive.add(maps if path.name == "maps" else path, path.name, filter=member)
        return {file.name: hashlib.sha256(file.read_bytes()).hexdigest()}

    def link_libraries(self):
        """The macros are programs that look for Swift's libraries where the computer that built them has
        its own, and then beside themselves."""
        if sys.platform != "linux":
            return
        for path in (Path(shutil.which("swiftc")).resolve().parents[1] / "lib/swift/linux").glob("*.so"):
            link = self.kit / "macros" / path.name
            if not link.is_symlink() or link.readlink() != path:
                link.unlink(missing_ok=True)
                link.symlink_to(path)

    def page(self, name):
        """The page that apps are loaded into. It has no app of its own."""
        script = build.bundle_script(self.kit / "package", hot=True)
        return build.page(name, script, (self.kit / "wasm.txt").read_text(), build.no_assets(self.source), self.notices)

    def assets(self, source, modules=()):
        """The images, colors, fonts, strings and files of the app and its packages, as the page reads them."""
        with tempfile.TemporaryDirectory() as work:
            manifest = build.read_assets(self.source, source, Path(work), modules)["manifest"]
        return json.dumps(manifest, separators=(",", ":")).encode()

    def arguments(self, modules):
        """For the compiler. `modules` is where it keeps modules it has made for imports."""
        maps = sorted((self.kit / "JavaScriptKit/Sources").glob("*/include/module.modulemap"))
        maps += [self.kit / "SQLite/include/module.modulemap"]
        maps += [p for p in sorted(self.source.rglob("include/module.modulemap")) if ".build" not in p.parts]
        maps += sorted((self.kit / "maps").iterdir())
        plugins = Path(shutil.which("swiftc")).resolve().parents[1] / "lib/swift/host/plugins"
        return ["-target", TARGET, "-sdk", self.paths["sdkRootPath"], "-resource-dir", str(self.resources),
                "-I", str(self.kit / "modules"), *LANGUAGE, "-Onone", "-suppress-warnings",
                "-module-cache-path", str(modules), "-plugin-path", str(plugins),
                *(part for path in self.macros()
                  for part in ("-load-plugin-executable", f"{path}#{path.name}")),
                *(part for path in maps for part in ("-Xcc", f"-fmodule-map-file={path}"))]
