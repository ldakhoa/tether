"""The Swift packages that an app uses, as modules to compile together with it.

Xcode's project file, or a Package.swift around the source, says which packages there are. SwiftPM
chooses their versions, or takes them from the app's Package.resolved, and fetches them. What the
source imports is then followed through their manifests. Only source can become WebAssembly, so a
package that is a compiled binary or a macro, or that needs Objective-C, is left out. `Packages.why`
says so once the app turns out to need it.
"""

from dataclasses import dataclass, field
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

import build

TOKEN = re.compile(r'/\*.*?\*/|^//[^\n]*|"(?P<quoted>(?:\\.|[^"\\])*)"|(?P<mark>[{}()=;,])|(?P<plain>[^\s{}()=;,"]+)', re.S | re.M)
# Where SwiftPM looks for a target that has no path.
PLACES = ("Sources", "Source", "src", "srcs")
C_SOURCES, HEADERS = {".c"}, {".h", ".inc", ".def", ".modulemap"}
OTHER_SOURCES = {".m": "Objective-C", ".mm": "Objective-C", ".cpp": "C++", ".cc": "C++", ".cxx": "C++", ".S": "assembly"}
# What is not copied into an app, or is read in another way (`build.read_assets`).
NOT_RESOURCES = {".swift", ".xcassets", ".xcdatamodeld", ".xcdatamodel", ".xcmappingmodel", ".entitlements", ".plist", ".metal",
                 ".xcprivacy", ".storyboard", ".xib", ".docc", ".xcodeproj", ".xcworkspace", ".md", ".h", ".m", ".c", ".pch", ".modulemap"}
# These only forbid what other packages write.
STRICTER = {"ExistentialAny", "MemberImportVisibility", "StrictConcurrency"}
# What "Approachable Concurrency" in Xcode's build settings stands for.
APPROACHABLE = ["DisableOutwardActorInference", "GlobalActorIsolatedTypesUsability", "InferIsolatedConformances",
                "InferSendableFromCaptures", "NonisolatedNonsendingByDefault"]
RESOURCE_LIMIT = 10 << 20
BUNDLE = "import Foundation\n\nextension Foundation.Bundle {\n    static let module = Bundle.main\n}\n"
PATTERN = re.compile(r'"([\w .+-]+)"')
ASSETS = {".xcassets", ".ttf", ".otf", ".xcstrings", ".lproj"}
LICENSE = re.compile(r"(licen[sc]e|copying|notice)(\.\w+)?", re.I)


def module_name(name):
    return re.sub(r"\W", "_", name)


def identity(place):
    """What SwiftPM calls a package: the last part of its address."""
    return re.sub(r"\.git$", "", str(place).rstrip("/").rpartition("/")[2]).lower()


@dataclass
class Module:
    """One target of a package."""
    name: str
    package: str
    folder: Path
    files: dict  # {path in the target: file}, the ones to compile
    needs: list  # names of other modules
    settings: list  # (kind, value), such as ("define", "NAME")
    local: bool  # part of the app's own source, so it can be edited
    resources: dict = field(default_factory=dict)  # {path in the app: file}
    headers: str = None  # the folder in a C target that others can include
    parts: list = None  # of a C target's files, those to compile, if the others are only included in them

    @property
    def is_c(self):
        return self.headers is not None


class Package:
    def __init__(self, folder, local, name=None):
        self.folder, self.local = folder, local
        self.identity = name or identity(folder)
        self.manifest = describe(folder)
        self.names = {self.identity, self.manifest["name"].lower()}
        self.targets = {target["name"]: target for target in self.manifest["targets"]}
        self.products = {product["name"]: product["targets"] for product in self.manifest["products"]}
        wanted, self.traits = ["default"], set()
        traits = {trait["name"]: trait.get("enabledTraits", []) for trait in self.manifest.get("traits") or []}
        while wanted:
            name = wanted.pop()
            if name in traits and name not in self.traits:
                self.traits.add(name)
                wanted += traits[name]
        self.traits.discard("default")

    def holds(self, condition):
        """Whether something in the manifest counts for an iPhone app that is being developed."""
        condition = condition or {}
        platforms, traits = condition.get("platformNames") or [], condition.get("traits") or []
        return ((not platforms or "ios" in platforms) and condition.get("config") in (None, "debug")
                and (not traits or bool(self.traits & set(traits))))

    def needs(self, target):
        """The names that a target depends on, each with the package that has it, if the manifest says so."""
        for item in target.get("dependencies", []):
            (kind, parts), = item.items()
            if self.holds(parts[-1]):
                yield parts[0], parts[1].lower() if kind == "product" and parts[1] else None, kind != "product"


def describe(folder):
    """A package's manifest as SwiftPM reads it. It is kept until the manifest changes."""
    text = b"".join(path.read_bytes() for path in sorted(folder.glob("Package*.swift")))
    kept = build.cache_folder() / "packages/manifests" / (hashlib.sha256(str(folder).encode() + b"\n" + text).hexdigest()[:32] + ".json")
    if not kept.is_file():
        kept.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory() as work:
            found = subprocess.run(["swift", "package", "--package-path", str(folder), "--scratch-path", work, "dump-package"],
                                   capture_output=True, text=True)
        if found.returncode:
            raise ValueError(f"SwiftPM could not read {folder / 'Package.swift'}.\n{found.stderr.strip()[-2000:]}")
        kept.write_text(found.stdout)
    return json.loads(kept.read_text())


def property_list(text):
    """Xcode's project file as dictionaries, lists and strings."""
    tokens = (found for found in TOKEN.finditer(text) if found.lastgroup)

    def value(found):
        if found["mark"] == "{":
            result = {}
            for key in tokens:
                if key["mark"] == "}":
                    return result
                next(tokens)  # =
                result[plain(key)] = value(next(tokens))
                next(tokens)  # ;
        if found["mark"] == "(":
            result = []
            for item in tokens:
                if item["mark"] == ")":
                    return result
                if item["mark"] != ",":
                    result.append(value(item))
        return plain(found)

    def plain(found):
        return found["plain"] or re.sub(r"\\(.)", r"\1", found["quoted"] or "")

    try:
        return value(next(tokens))
    except StopIteration:
        raise ValueError("Xcode's project file is cut short.") from None


def requirement(asked):
    """A version as Package.swift writes it, from Xcode's project file."""
    kind, least = asked["kind"], asked.get("minimumVersion")
    return {"upToNextMajorVersion": f'from: "{least}"', "upToNextMinorVersion": f'.upToNextMinor(from: "{least}")',
            "versionRange": f'"{least}"..<"{asked.get("maximumVersion")}"', "exactVersion": f'exact: "{asked.get("version")}"',
            "branch": f'branch: {json.dumps(asked.get("branch"))}', "revision": f'revision: "{asked.get("revision")}"'}[kind]


def declared(item):
    """The same from a manifest: (package, its folder or None, what Package.swift writes for it)."""
    (kind, (found,)), = item.items()
    if kind == "fileSystem":
        return found["identity"], Path(found["path"]), None
    if kind != "sourceControl":
        return found["identity"], None, None
    (_, (place,)), = found["location"].items()
    (rule, (asked,)), = found["requirement"].items()
    text = f'"{asked["lowerBound"]}"..<"{asked["upperBound"]}"' if rule == "range" else f"{rule}: {json.dumps(asked)}"
    return found["identity"], None, f'.package(url: {json.dumps(place["urlString"] if isinstance(place, dict) else place)}, {text})'


def newest(one, other):
    """Of two rules for one package, the one that asks for the later version."""
    def version(text):
        return [int(part) for part in re.findall(r"\d+", (re.search(r'"(\d+[\d.]*)"?', text.partition(", ")[2]) or [""])[0])]
    return max(one, other, key=version)


class Project:
    """What is around an app's source: its Xcode projects, or the package that it is a target of."""

    def __init__(self, source):
        self.source, self.folder, self.own = source, None, None
        # Of Xcode's target that has the source: its files elsewhere, and the files here that only others have.
        self.shared, self.others, self.most = [], set(), 0
        self.settings = []
        self.remote, self.linked, self.folders = {}, {}, []
        place = source if source.is_dir() else source.parent
        above = [place, *place.parents]
        # No further than the repository, or a folder like `App` of `App/Sources/App` when it is in none.
        self.root = next((folder for folder in above if (folder / ".git").exists()), None)
        for folder in above[:above.index(self.root) + 1 if self.root else 3]:
            projects = sorted(folder.glob("*.xcodeproj/project.pbxproj"))
            if projects:
                self.folder = folder
                for path in projects:
                    self.read(path, folder)
                return
            if folder != source and (folder / "Package.swift").is_file() and self.is_target(folder, source):
                self.folder = folder
                return

    def is_target(self, folder, source):
        # A package can use another one that is called like its own folder.
        package = Package(folder, True, str(folder))
        for target in package.targets.values():
            if target["type"] != "test" and (place := target_folder(package, target)) and place.resolve() == source:
                self.own = package, target
                return True
        return False

    def read(self, path, folder):
        objects = property_list(path.read_text(errors="replace")).get("objects", {})
        kinds = {}
        for key, item in objects.items():
            kinds.setdefault(item.get("isa"), {})[key] = item
        packages = {}
        for key, item in kinds.get("XCRemoteSwiftPackageReference", {}).items():
            name = packages[key] = identity(item["repositoryURL"])
            self.remote[name] = f'.package(url: {json.dumps(item["repositoryURL"])}, {requirement(item["requirement"])})'
        for item in kinds.get("XCLocalSwiftPackageReference", {}).values():
            self.folders.append(Path(os.path.normpath(folder / item["relativePath"])))
        for item in kinds.get("XCSwiftPackageProductDependency", {}).values():
            if item.get("package") in packages and not item["productName"].startswith("plugin:"):
                self.linked[item["productName"]] = packages[item["package"]]
        self.read_targets(objects, folder / objects[next(iter(kinds["PBXProject"]))].get("projectDirPath", ""))

    def read_targets(self, objects, folder):
        """Which files each target of the project has."""
        places, files, members = {}, {}, {}

        def place(key, parent):
            """Where the files and groups of the project are."""
            item = objects.get(key, {})
            start = {"<group>": parent, "SOURCE_ROOT": folder}.get(item.get("sourceTree", "<group>"))
            path = places[key] = start and Path(os.path.normpath(start / item.get("path", "")))
            for child in item.get("children", []):
                place(child, path)

        for item in objects.values():
            if item.get("isa") == "PBXProject":
                place(item.get("mainGroup"), folder)
        for key, item in objects.items():
            if item.get("isa") == "PBXNativeTarget":
                listed = [objects.get(file, {}).get("fileRef") for phase in item.get("buildPhases", [])
                          if objects.get(phase, {}).get("isa") == "PBXSourcesBuildPhase" for file in objects[phase].get("files", [])]
                members[key] = {path for file in listed if (path := places.get(file)) and path.suffix == ".swift"}
        # Since Xcode 16 a target has whole folders, and a list of what differs in each.
        for key, item in objects.items():
            if item.get("isa") == "PBXFileSystemSynchronizedRootGroup" and places.get(key):
                every = {path for path in places[key].rglob("*.swift") if path.is_file()}
                differs = {found["target"]: {places[key] / name for name in found.get("membershipExceptions", [])}
                           for found in (objects.get(name, {}) for name in item.get("exceptions", [])) if "target" in found}
                for target in members:
                    has = key in objects[target].get("fileSystemSynchronizedGroups", [])
                    members[target] |= (every if has else set()) ^ (differs.get(target, set()) & every)
        apps = [key for key in members if objects[key].get("productType") == "com.apple.product-type.application"]
        count = {key: sum(self.source in path.parents for path in members[key]) for key in apps}
        app = max(apps, key=count.get, default=None)
        if app and count[app] > self.most:
            self.most = count[app]
            self.shared = sorted(path for path in members[app] if self.source not in path.parents and path.is_file())
            self.others = set().union(*members.values()) - members[app]
            self.settings = self.read_settings(objects, objects[app])

    def read_settings(self, objects, target):
        """What Xcode's build settings say about the language, in the form of `Module.settings`."""
        found = {}
        for item in [*(item for item in objects.values() if item.get("isa") == "PBXProject"), target]:
            listed = objects.get(item.get("buildConfigurationList"), {}).get("buildConfigurations", [])
            kinds = {objects[key].get("name"): objects[key].get("buildSettings", {}) for key in listed if key in objects}
            found.update(kinds.get("Debug") or next(iter(kinds.values()), {}))
        conditions = found.get("SWIFT_ACTIVE_COMPILATION_CONDITIONS", "")
        conditions = conditions.split() if isinstance(conditions, str) else conditions
        settings = [("define", name) for name in conditions if name.isidentifier() and name != "DEBUG"]
        if found.get("SWIFT_DEFAULT_ACTOR_ISOLATION") == "MainActor":
            settings.append(("defaultIsolation", "MainActor"))
        if found.get("SWIFT_APPROACHABLE_CONCURRENCY") == "YES":
            settings += [("enableUpcomingFeature", name) for name in APPROACHABLE]
        return settings

    def files(self, files):
        """The app's Swift files as Xcode's target has them. One that the project does not know counts too."""
        kept = {name: path for name, path in files.items() if path not in self.others}
        return kept | {Path("outside") / path.relative_to(self.folder) if self.folder in path.parents else Path("outside") / path.name: path
                       for path in self.shared}

    def resolved(self):
        """The app's own list of versions."""
        places = [*self.folder.glob("*.xcworkspace"), *self.folder.glob("*.xcodeproj/project.xcworkspace"), *(self.root or self.folder).glob("*.xcworkspace")]
        found = [place / "xcshareddata/swiftpm/Package.resolved" for place in places] + [self.folder / "Package.resolved"]
        return next((path for path in found if path.is_file()), None)

    def package_folders(self):
        """Every package in the repository. The project may only name its folder."""
        for folder, folders, names in os.walk(self.root or self.folder):
            folders[:] = sorted(name for name in folders if name not in build.SKIPPED and not name.startswith("."))
            if "Package.swift" in names:
                yield Path(folder)


def target_folder(package, target):
    if target.get("path"):
        return package.folder / target["path"]
    for place in PLACES:
        if (package.folder / place / target["name"]).is_dir():
            return package.folder / place / target["name"]
    # One target can have all of the folder.
    return next((package.folder / place for place in PLACES if (package.folder / place).is_dir()), None)


def under(folder):
    """Every path below a folder. A package can link to folders of its own, which `rglob` passes by."""
    wanted, seen, found = [folder], set(), []
    while wanted:
        place = wanted.pop()
        if place.resolve() not in seen:
            seen.add(place.resolve())
            for path in place.iterdir():
                found.append(path)
                wanted += [path] if path.is_dir() else []
    return sorted(found)


def files_in(folder, target):
    """A target's files, as SwiftPM finds them: {path in the target: file}."""
    left_out = [Path(name) for name in target.get("exclude", [])]
    only = [Path(name) for name in target.get("sources") or []]
    found = {}
    for path in under(folder):
        name = path.relative_to(folder)
        if (path.is_file() and not build.SKIPPED.intersection(name.parts)
                and not any(part.startswith(".") or part.endswith(".docc") for part in name.parts)
                and not any(part == name or part in name.parents for part in left_out)):
            found[name] = path
    chosen = {name for name in found if not only or Path(".") in only or any(part == name or part in name.parents for part in only)}
    return found, chosen


def resources(folder, target=None):
    """The files that an app or a target brings along unchanged, by the path under which its code finds them."""
    found = {}

    def add(path, name):
        if path.stat().st_size > RESOURCE_LIMIT:
            print(f"{path.name} is left out of the preview, because it is larger than {RESOURCE_LIMIT >> 20} MB.", file=sys.stderr)
        else:
            found.setdefault(str(name), path)

    def process(path):
        """As Xcode does: without the folder that a file is in, unless that is a language."""
        if path.is_file():
            add(path, path.name)
            return
        for item in sorted(path.rglob("*")):
            name = item.relative_to(path)
            if (item.is_file() and not item.name.startswith(".") and not build.SKIPPED.intersection(name.parts)
                    and not any(Path(part).suffix in NOT_RESOURCES for part in name.parts)
                    and not any((parent / "Package.swift").is_file() for parent in item.parents if path in parent.parents)):
                language = next((part for part in (path.name, *name.parts) if part.endswith(".lproj")), None)
                add(item, f"{language}/{item.name}" if language else item.name)

    if target is None:
        process(folder)
        return found
    for item in target.get("resources", []):
        path = folder / item["path"]
        if "copy" in item["rule"] and path.is_dir():
            for file in sorted(path.rglob("*")):
                if file.is_file():
                    add(file, file.relative_to(path.parent))
        elif path.exists() and path.suffix not in NOT_RESOURCES:
            process(path)
    # These come along without being named.
    for path in sorted([*folder.rglob("*.xcstrings"), *folder.rglob("*.lproj")]):
        process(path)
    return found


def has_assets(folder):
    return any(path.suffix in ASSETS for path in folder.rglob("*"))


def content(name, paths):
    """What the page has for these files, which are all found under the same name. Strings are put together."""
    texts = [path.read_bytes() for path in paths]
    if len(texts) > 1 and name.endswith(".xcstrings"):
        tables = [json.loads(text) for text in texts]
        return json.dumps({**tables[0], "strings": {key: value for table in reversed(tables)
                                                    for key, value in table.get("strings", {}).items()}}).encode()
    if len(texts) > 1 and name.endswith(".strings"):
        try:
            return "\n".join(text.decode() for text in reversed(texts)).encode()
        except UnicodeDecodeError:
            pass
    return texts[0]


def sources(runtime, module, folder):
    """A module's files, with what Xcode and SwiftPM add to them. That is written to `folder`."""
    if module.is_c and not module.files:
        return system_library(module, folder)
    files = dict(module.files)
    if not module.is_c:
        files |= build.generated_sources(runtime, module.folder, files, folder, module.name)
        if any(re.search(rb"\.module\b", path.read_bytes()) for path in files.values()):
            path = folder / "TetherBundle.swift"
            folder.mkdir(parents=True, exist_ok=True)
            path.write_text(BUNDLE)
            files[Path(path.name)] = path
    return files


def system_library(module, folder):
    """A package's own module for the SQLite that iOS has, with the one of the runtime in its place."""
    shutil.rmtree(folder, ignore_errors=True)
    (folder / "include").mkdir(parents=True)
    for path in module.folder.iterdir():
        if path.suffix in HEADERS:
            text = path.read_text(errors="replace")
            if path.suffix == ".modulemap":
                text = re.sub(r"\[system\]|^\s*link .*$", "", text, flags=re.M)
                text = re.sub(r'header "/[^"]*/([^"/]+)"', r'header "\1"', text)
            (folder / "include" / path.name).write_text(text)
    for name in re.findall(r'header "([^"]+)"', (folder / "include/module.modulemap").read_text()):
        if not (folder / "include" / name).is_file():
            (folder / "include" / name).write_text(f"#include <{name}>\n")
    (folder / "library.c").write_text("")
    return {path.relative_to(folder): path for path in sorted(folder.rglob("*")) if path.is_file()}


class Packages:
    """The modules of an app's packages, in the order to compile them in."""

    def __init__(self, source, files):
        self.source, self.problems, self.modules = source, {}, []
        self.local, self.remote = {}, {}
        self.project = Project(source)
        self.files, self.settings = self.project.files(files), self.project.settings
        imported = {name for path in self.files.values() for name in build.IMPORT.findall(path.read_text(errors="replace"))}
        imported -= set(build.FRAMEWORKS) | set(build.PRODUCTS)
        if not self.project.folder:
            return
        self.rules = dict(self.project.remote)
        # What the source needs first: (name, package or None).
        first = []
        if self.project.own:
            package, target = self.project.own
            self.add_local(package)
            first += [(package, *need) for need in package.needs(target)]
        linked = {module_name(name): (name, package) for name, package in self.project.linked.items()}
        missing = imported - {name for _, name, _, _ in first}
        for name in sorted(missing & set(linked)):
            first.append((None, *linked[name], False))
        missing -= set(linked)
        for name in sorted(missing):
            if package := self.find_local(name):
                first.append((package, name, None, True))
                missing.discard(name)
        if missing and not self.project.own:
            # The app links these, but imports nothing of that name.
            first += [(None, name, package, False) for name, package in self.project.linked.items()
                      if module_name(name) not in imported | set(build.FRAMEWORKS) and package not in {item[2] for item in first}]
        asked = None
        while True:
            self.products, self.found = set(), {}
            for package, name, place, near in first:
                self.need(package, name, place, near)
            if asked == (self.products, set(self.rules)) or not self.products:
                break
            asked = set(self.products), set(self.rules)
            self.fetch()
        self.modules = list(self.found.values())

    def find_local(self, name):
        """The package in the app's repository that has a module."""
        if not hasattr(self, "nearby"):
            self.nearby = list(dict.fromkeys([*self.project.folders, *self.project.package_folders()]))
        for folder in self.nearby:
            path = folder / "Package.swift"
            if not path.is_file() or name not in {module_name(text) for text in PATTERN.findall(path.read_text(errors="replace"))}:
                continue
            package = self.local.get(identity(folder)) or Package(folder, True)
            if any(module_name(target) == name and item["type"] != "test" for target, item in package.targets.items()):
                self.add_local(package)
                return package
        return None

    def add_local(self, package):
        """A package in a folder of the computer, with the ones in folders that it names."""
        if package.identity in self.local:
            return
        self.local[package.identity] = package
        for item in package.manifest["dependencies"]:
            name, folder, rule = declared(item)
            if folder:
                self.add_local(Package(folder, True, name))
            elif rule:
                self.rules[name] = newest(rule, self.rules[name]) if name in self.rules else rule

    def need(self, package, name, place, near, by=None):
        """Put the modules behind a name into `found`, after the ones that they need. Returns them."""
        if package and near:
            target = package.targets.get(name) or next(
                (item for item in package.targets.values() if module_name(item["name"]) == name), None)
            if target:
                return self.add(package, target)
        everything = [*self.local.values(), *self.remote.values()]
        for other in sorted(everything, key=lambda item: place not in (item.identity, *item.names)):
            if name in other.products:
                if other.identity in self.rules:
                    self.products.add((name, other.identity))
                return [found for target in other.products[name] for found in self.add(other, other.targets[target])]
        # Not fetched yet. Without a package's name, it is the package of the same name, or in an old
        # manifest any that it lists.
        place = place or name.lower()
        if place in self.rules:
            self.products.add((name, place))
        elif package and package.local:
            names = {declared(item)[0] for item in package.manifest["dependencies"]} & set(self.rules)
            self.products.update((None, item) for item in names - set(self.remote))
        return []

    def add(self, package, target):
        name = module_name(target["name"])
        if name in self.found or name in self.problems or name in build.FRAMEWORKS:
            return [name]
        folder, kind = target_folder(package, target), target["type"]
        if kind in ("plugin", "test"):
            return []
        if kind in ("binary", "macro"):
            self.problems[name] = (f"{package.identity} is only published as a compiled binary" if kind == "binary"
                                   else f"{package.identity} uses a macro of its own, {name}")
            return [name]
        if kind == "system":
            module = self.system(package, name, folder)
            if module:
                self.found[name] = module
            return [name]
        if not folder or not folder.is_dir():
            self.problems[name] = f"{package.identity} has no source for {name}"
            return [name]
        every, chosen = files_in(folder, target)
        other = {OTHER_SOURCES[path.suffix] for path in chosen if path.suffix in OTHER_SOURCES}
        swift = {path: every[path] for path in chosen if path.suffix == ".swift"}
        parts = sorted(path for path in chosen if path.suffix in C_SOURCES)
        if other and not swift:
            self.problems[name] = f"{name} in {package.identity} is written in {' and '.join(sorted(other))}"
            return [name]
        needs = []
        for need, place, near in package.needs(target):
            needs += self.need(package, need, place, near)
        settings = [("define", "SWIFT_PACKAGE"), *(("define", trait) for trait in sorted(package.traits))]
        for item in target.get("settings", []):
            if item["tool"] == ("swift" if swift else "c") and package.holds(item.get("condition")):
                (what, value), = item["kind"].items()
                value = value.get("_0") if isinstance(value, dict) else value
                if what != "unsafeFlags" and value not in STRICTER:
                    settings.append((what, value))
        if not swift:
            # Also what the manifest leaves out: one file can include all others.
            files = {path.relative_to(folder): path for path in under(folder) if path.suffix in C_SOURCES | HEADERS}
        module = Module(name, package.identity, folder, dict(sorted((swift or files).items())), list(dict.fromkeys(needs)), settings,
                        package.local, resources(folder, target))
        if not swift:
            module.parts = parts
            module.headers = target.get("publicHeadersPath") or "include"
        self.found[name] = module
        return [name]

    def system(self, package, name, folder):
        """A package's module for a library of the system. There is one: SQLite."""
        text = (folder / "module.modulemap").read_text(errors="replace") if folder and (folder / "module.modulemap").is_file() else ""
        if 'link "sqlite3"' not in text:
            self.problems[name] = f"{package.identity} needs {name}, a library of the system"
            return None
        return Module(name, package.identity, folder, {}, [], [], package.local, headers="include")

    def fetch(self):
        """Let SwiftPM choose and fetch the packages that are on other computers."""
        folder = build.cache_folder() / "packages" / hashlib.sha256(str(self.source).encode()).hexdigest()[:16]
        named = sorted({package for _, package in self.products})
        lines = "".join(f"        {self.rules[name]},\n" for name in named)
        products = "".join(f"            .product(name: {json.dumps(name)}, package: {json.dumps(package)}),\n"
                           for name, package in sorted(item for item in self.products if item[0]))
        text = ("// swift-tools-version: 6.1\nimport PackageDescription\n\nlet package = Package(\n    name: \"Packages\",\n"
                f"    dependencies: [\n{lines}    ],\n"
                f'    targets: [.target(name: "Packages", dependencies: [\n{products}        ])]\n)\n')
        versions = self.project.resolved()
        pins = versions.read_bytes() if versions else b""
        asked, done = hashlib.sha256(text.encode() + pins).hexdigest(), folder / "done"
        if not done.is_file() or done.read_text() != asked:
            print("Getting the app's packages: " + ", ".join(named), file=sys.stderr, flush=True)
            (folder / "Sources/Packages").mkdir(parents=True, exist_ok=True)
            (folder / "Sources/Packages/Packages.swift").write_text("")
            (folder / "Package.swift").write_text(text)
            if pins:
                (folder / "Package.resolved").write_bytes(pins)
            try:
                build.run("swift", "package", "--package-path", str(folder), "resolve")
            except subprocess.CalledProcessError:
                raise ValueError("SwiftPM could not get the app's packages. Its output above says why.") from None
            done.write_text(asked)
        state = json.loads((folder / ".build/workspace-state.json").read_text())
        for item in state["object"]["dependencies"]:
            name = item["packageRef"]["identity"]
            if name not in self.local and name not in self.remote:
                self.remote[name] = Package(folder / ".build/checkouts" / item["subpath"], False, name)

    def why(self, message):
        """What to add to the compiler's message when it misses a module that was left out."""
        names = re.findall(r"no such module '(\w+)'", message)
        return "".join(f"\n{self.problems[name]}, which a preview cannot use." for name in dict.fromkeys(names) if name in self.problems)

    def licenses(self):
        """The license of each package that the app has code from."""
        folders = {package.identity: package.folder for package in self.remote.values()} if self.modules else {}
        used = [name for name in folders if name in {module.package for module in self.modules}]
        return "".join(f"\n\n----\n\n{name}\n\n{path.read_text(errors='replace').strip()}" for name in used
                       for path in sorted(folders[name].iterdir()) if path.is_file() and LICENSE.fullmatch(path.name))

    def folders(self):
        """Where else the app's own source is."""
        return [package.folder for package in self.local.values()] + self.project.shared
