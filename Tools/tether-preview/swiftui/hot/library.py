"""The app's Swift packages, compiled for the page that has the runtime.

Each module of a package is compiled once and kept for every app that uses the same source. All that
an app needs become one WebAssembly module, which the page loads before the app.
"""

from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

import build
import packages
from hot import plan
from hot.runtime import TARGET

JOBS = 4
KEPT = 14 * 24 * 3600  # seconds after its last use
# So that an edit can replace functions of a package in the app's own repository.
REPLACEABLE = ["-enable-implicit-dynamic", "-enable-private-imports"]
FLAGS = {"define": "-D", "enableUpcomingFeature": "-enable-upcoming-feature", "enableExperimentalFeature": "-enable-experimental-feature",
         "defaultIsolation": "-default-isolation"}


@dataclass
class Compiled:
    """A module, with its files as the compiler gets them, and the folder for what the compiler makes of them."""
    module: packages.Module
    files: dict
    folder: Path


def driver(arguments):
    """The compiler's own arguments for `swiftc`, which has no use for plugins itself."""
    result, parts = [], iter(arguments)
    for part in parts:
        result += ["-Xfrontend", part, "-Xfrontend", next(parts)] if "-plugin-" in part else [part]
    return result


def flags_for(settings):
    return [part for kind, value in settings if kind in FLAGS for part in (FLAGS[kind], value)]


def read(runtime, modules, work):
    """The modules as they are in the source now. The same source always gets the same folder."""
    found, keys = [], {}
    c_modules = {module.name for module in modules if module.is_c}
    method = Path(__file__).read_bytes() + repr((build.IMPLICIT, plan.EXPRESSIONS)).encode()
    for module in modules:
        files = {name: build.read_source(path, c_modules) for name, path in
                 packages.sources(runtime.source, module, work / "generated" / module.name).items()}
        key = keys[module.name] = hashlib.sha256(repr((
            runtime.key, method, module.name, module.settings, module.local, [keys.get(name) for name in module.needs],
            [(str(name), hashlib.sha256(data).digest()) for name, data in files.items()])).encode()).hexdigest()[:32]
        found.append(Compiled(module, files, runtime.folder / "packages" / key))
    return found


class Library:
    """The packages that the running app has, and what an edit replaces in them."""

    def __init__(self):
        self.compiled, self.imports, self.part = [], [], None
        self.symbols, self.memory, self.table = frozenset(), None, None
        # {module: (what a patch has to replace in it, its declarations)}, and what patches have replaced.
        self.changes, self.touched, self.latest = {}, {}, []
        self.trees = {}

    def compile(self, runtime, found, arguments):
        """Compile what was never compiled before. Returns the object files."""
        self.compiled = self.latest = found
        for item in found:
            if not item.folder.is_dir():
                item.folder.parent.mkdir(exist_ok=True)
                with tempfile.TemporaryDirectory(dir=item.folder.parent) as place:
                    place = Path(place) / "module"
                    for name, data in item.files.items():
                        (place / "source" / name).parent.mkdir(parents=True, exist_ok=True)
                        (place / "source" / name).write_bytes(data)
                    if item.module.is_c:
                        compile_c(item.module, place, item.files, runtime.paths["sdkRootPath"],
                                  [f"-I{runtime.kit / 'SQLite/include'}", *(part for part in self.imports if part.startswith("-I/"))])
                    else:
                        compile_swift(item.module, place, item.files, [*arguments, *self.imports])
                    try:
                        place.rename(item.folder)
                    except OSError:  # Another build was faster.
                        if not item.folder.is_dir():
                            raise
            os.utime(item.folder)
            if item.module.is_c:
                headers = item.folder / "source" / item.module.headers
                self.imports += ["-Xcc", f"-fmodule-map-file={headers / 'module.modulemap'}", "-Xcc", f"-I{headers}",
                                 "-Xcc", f"-I{runtime.kit / 'SQLite/include'}"]
            else:
                self.imports += ["-I", str(item.folder)]
        # Every edit of a package leaves a version behind.
        for path in (runtime.folder / "packages").iterdir() if found else ():
            if path.stat().st_mtime < time.time() - KEPT:
                shutil.rmtree(path, ignore_errors=True)
        return [path for item in found for path in sorted(item.folder.glob("*.o"))]

    def is_latest(self, found):
        return [(item.module.name, item.files) for item in self.latest] == [(item.module.name, item.files) for item in found]

    def edit(self, found, work):
        """What a patch has to replace, in the form of `changes`. Raises `Whole` if that is not enough."""
        if ([(item.module.name, item.module.settings, item.module.local) for item in self.compiled]
                != [(item.module.name, item.module.settings, item.module.local) for item in found]):
            raise plan.Whole("it uses other packages")
        changes, touched = {}, {}
        for before, now in zip(self.compiled, found):
            name = now.module.name
            if before.files == now.files and name not in self.touched:
                continue
            if before.module.is_c or not before.module.local:
                raise plan.Whole("one of its packages changed")
            one, other = self.parse(before, work), self.parse(now, work)
            if plan.unseen(one, other, texts(before), texts(now)):
                raise plan.Whole("one of its packages changed")
            made, replaced = plan.patch(one, other, self.touched.get(name, set()))
            touched[name] = self.touched.get(name, set()) | replaced
            if made:
                changes[name] = made, other
        return changes, touched

    def parse(self, item, work):
        """The declarations of a module's files. Only what differs is read again."""
        def one(name):
            key = item.module.name, name, item.files[name]
            if key not in self.trees:
                with tempfile.TemporaryDirectory(dir=work) as place:
                    path = Path(place) / name.name
                    path.write_bytes(item.files[name])
                    self.trees[key] = plan.parse(path, TARGET)
            return self.trees[key]

        from hot.engine import CompileError
        with ThreadPoolExecutor(JOBS) as pool:
            try:
                return dict(zip(item.files, pool.map(one, item.files)))
            except SyntaxError as error:
                raise CompileError(re.sub(r"^/\S*/([^/\s]+:\d+:\d+: )", rf"{item.module.name}/\1", str(error), flags=re.M)) from None


def texts(item):
    """What counts in each file."""
    return {name: plan.code(data.decode()) for name, data in item.files.items()}


def compile_swift(module, place, files, arguments):
    from hot.engine import CompileError, readable
    flags = [part for flag in REPLACEABLE for part in ("-Xfrontend", flag)] if module.local else []
    files = [place / "source" / name for name in files]
    if module.local and any(re.search(rb"^\s*(@\w+ )*import SwiftUI\b", path.read_bytes(), re.M) for path in files):
        files.append(place / "source/TetherHotViews.swift")
        files[-1].write_text("import SwiftUI\n" + plan.EXPRESSIONS)
    made = subprocess.run(
        ["swiftc", "-c", "-module-name", module.name, "-parse-as-library", "-package-name", "app",
         *build.IMPLICIT, *driver(arguments), *flags_for(module.settings), *flags,
         "-enable-batch-mode", "-j", str(min(JOBS, os.cpu_count() or 1)), "-emit-module", "-emit-module-path",
         str(place / f"{module.name}.swiftmodule"), *map(str, files)],
        cwd=place, capture_output=True, text=True)
    if made.returncode:
        raise CompileError(f"{module.name} of the package {module.package} does not compile for the preview.\n"
                           + readable(made.stderr + made.stdout, place / "source"))


def compile_c(module, place, files, sysroot, headers_of_others):
    from hot.engine import CompileError
    source, headers = place / "source", place / "source" / module.headers
    include = [f"-I{headers}", *headers_of_others]
    include += [f"-I{source / value}" for kind, value in module.settings if kind == "headerSearchPath"]
    defines = [f"-D{value}" for kind, value in module.settings if kind == "define"]
    clang = Path(shutil.which("swiftc")).resolve().parent / "clang"
    for number, name in enumerate(module.parts or []):
        made = subprocess.run([str(clang), "-target", TARGET, "--sysroot", sysroot, "-Os", "-fPIC", "-w", "-c",
                               *include, *defines, str(source / name), "-o", str(place / f"{number}.o")],
                              capture_output=True, text=True)
        if made.returncode:
            raise CompileError(f"{module.name} of the package {module.package} does not compile for the preview.\n"
                               + made.stderr.replace(str(source) + "/", "")[:4000])
    if not (headers / "module.modulemap").is_file():
        umbrella = next((f'umbrella header "{path}"' for path in (Path(f"{module.name}.h"), Path(module.name) / f"{module.name}.h")
                         if (headers / path).is_file()), 'umbrella "."')
        (headers / "module.modulemap").write_text(f"module {module.name} {{\n    {umbrella}\n    export *\n}}\n")
