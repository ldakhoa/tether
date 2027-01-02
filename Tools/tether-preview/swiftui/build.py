#!/usr/bin/env python3
"""Compile SwiftUI source to WebAssembly on Linux or macOS and serve it to Tether Preview.

    id=$(build.py build Sources/App)           # prints a 64-character build ID
    build.py serve "$id" --port 3211
    tether-preview --swift-port 3211 --build-id "$id"

    build.py watch Sources/App                 # opens Tether and follows your edits

`build -o App.html` also writes the page as one file, and `export` writes Tether's page around a
build as a folder for a static host. No Mac, Xcode or simulator is used.
"""

import argparse
import base64
import gzip
import hashlib
import html
import json
import mimetypes
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
SWIFT_VERSION = "6.4.4"
SDK = f"swift-{SWIFT_VERSION}-RELEASE_wasm"
SDK_URL = (f"https://download.swift.org/swift-{SWIFT_VERSION}-release/wasm-sdk/"
           f"swift-{SWIFT_VERSION}-RELEASE/{SDK}.artifactbundle.tar.gz")
SDK_SHA256 = "01e9c7af493f398d545050d5279901fff0fd9f3d0bd2fb345fd5ea862063a734"
# An independent implementation of SwiftUI's API that draws to a canvas (Apache-2.0).
RUNTIME_URL = "https://github.com/iamcgn/swiftui-web.git"
RUNTIME_COMMIT = "1da50450b54f9fe21adcc2d2c6fd75a0657f832b"
# What Tether changes in it: an app keeps clear of the camera and the home indicator of a drawn device,
# and a text field shows what is typed when only the field reads the text from an observable model.
RUNTIME_PATCH = HERE / "swiftui-web.patch"
# What Tether Preview requires of the page it embeds.
SANDBOX = "sandbox allow-scripts; connect-src 'none'; base-uri 'none'; form-action 'none'"
DEVICES = {"iphone": "phone", "iphone-duo": "duo", "ipad": "tablet"}
SKIPPED = {".build", ".git", ".swiftpm", "DerivedData", "Pods", "Carthage", "node_modules"}

MANIFEST = """\
// swift-tools-version: 6.1
// Written by Tools/tether-preview/swiftui/build.py.
import PackageDescription

let package = Package(
    name: "PreviewApp",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(name: "SwiftUIWeb", path: %(runtime)s%(ui_traits)s),
        .package(name: "Shadows", path: %(shadows)s%(shadow_traits)s),
        .package(url: "https://github.com/swiftwasm/JavaScriptKit.git", exact: "0.58.0"),
    ],
    targets: [
        .executableTarget(
            name: "PreviewApp",
            dependencies: [
                .product(name: "SwiftUIWebCanvas", package: "SwiftUIWeb"),
%(needs)s            ],
            swiftSettings: [.swiftLanguageMode(.v5), .enableUpcomingFeature("BareSlashRegexLiterals")%(settings)s],
            linkerSettings: [.unsafeFlags(["-Xlinker", "-z", "-Xlinker", "stack-size=4194304"],
                                          .when(platforms: [.wasi]))]
        ),
%(packages)s    ]
)
"""
# The same for a target of a package that the app uses (packages.py).
SWIFT_TARGET = """\
        .target(
            name: "%(name)s",
            dependencies: [
%(needs)s            ],
            swiftSettings: [.swiftLanguageMode(.v5)%(settings)s]
        ),
"""
C_TARGET = """\
        .target(name: "%(name)s", dependencies: [%(needs)s], %(parts)spublicHeadersPath: "%(headers)s", cSettings: [%(settings)s]),
"""
# On iOS a file sees the C library without importing it.
IMPLICIT = ["-Xfrontend", "-import-module", "-Xfrontend", "WASILibc"]

# SwiftUIWeb's stand-ins for Apple's other frameworks, by the package that has them, and for some packages
# that have no source to compile.
FRAMEWORKS = {name: package for package, names in {
    "SwiftUIWeb": """
        ActivityKit AppIntents ARKit AudioToolbox AuthenticationServices AVFAudio AVFoundation AVKit BackgroundTasks
        Charts CloudKit Contacts ContactsUI CoreHaptics CoreMotion CoreSpotlight CoreTelephony CoreTransferable CryptoKit
        EventKit EventKitUI FoundationModels GameKit HealthKit Intents IntentsUI JavaScriptCore LinkPresentation MapKit
        MediaPlayer NaturalLanguage PDFKit PencilKit Photos PhotosUI QuickLook SceneKit Speech SpriteKit SQLite3 StoreKit
        SwiftData TipKit Translation WatchConnectivity WeatherKit WebKit WidgetKit
        Firebase FirebaseAnalytics FirebaseAuth FirebaseCore FirebaseFirestore FirebaseFirestoreSwift MapLibre SDWebImage
        SDWebImageSwiftUI SDWebImageWebPCoder Sentry SentrySwiftUI""",
    "Shadows": """
        Accelerate CommonCrypto Compression CoreData CoreFoundation CoreGraphics CoreImage CoreServices CoreText Dispatch
        ImageIO LocalAuthentication Metal MetalKit MobileCoreServices Network os OSLog QuartzCore SafariServices Security
        simd Symbols SystemConfiguration UniformTypeIdentifiers Vision""",
}.items() for name in names.split()}
# Not a product of its own: the smallest one that brings it.
PRODUCTS = {"CoreLocation": "WeatherKit"}
IMPORT = re.compile(r"^\s*(?:@\w+(?:\([^)]*\))?\s+)*(?:(?:public|package|internal|fileprivate|private)\s+)?import\s+"
                    r"(?:(?:struct|class|enum|protocol|typealias|func|var|let)\s+)?(\w+)", re.M)

CONDITION = re.compile(rb"^[ \t]*#(?:if|elseif)\b.*", re.M)
SIMULATOR = re.compile(rb"\bos\(\s*iOS\s*\)|\btargetEnvironment\(\s*simulator\s*\)")
# The compiler for WebAssembly comes with them, and the runtime does not have them.
TESTING = re.compile(rb"\bcanImport\(\s*(?:XCTest|Testing)\s*\)")
# What is false in a file that imports the module: the first is not the runtime's, and the second is for
# a look at the running program, which packages take in debug builds.
ONLY_WITH = {"XCTest": re.compile(rb"\bos\(\s*WASI\s*\)"), "MachO": re.compile(rb"\bDEBUG\b")}
# What stands in the way where there is no Objective-C, and what the file has in its place.
WITHOUT_OBJC = [
    # The runtime can only make an object of a class that is final.
    (re.compile(rb"^((?:[ \t]*@\w+(?:\([^)\n]*\))?\s+)*[ \t]*(?:(?:public|internal|fileprivate|private)\s+)?)"
                rb"(class\s+\w+\s*:[^{\n]*\bUI(?:Application|WindowScene|Scene)Delegate\b)", re.M), rb"\1final \2"),
    (re.compile(rb"@objc(?:Members|\([\w:]+\))?(?![\w(])"), lambda name: b" " * len(name[0])),
    # A protocol has no optional methods, so the question mark of a call is an error.
    (re.compile(rb"(?<=\.)(urlSession|tableView|collectionView)\?(?=\()"), rb"\1 "),
]
# There is also no NSNumber in an `Any` that has a number, and SwiftyJSON would have no numbers.
AMENDED = {"SwiftyJSON.swift": (b"        return d\n    default:", b"        return d\n    default: "
           b"if let value = object as? Bool { return NSNumber(value: value) }; "
           b"if let value = object as? any BinaryInteger { return NSNumber(value: Int(value)) }; "
           b"if let value = object as? any BinaryFloatingPoint { return NSNumber(value: Double(value)) }")}


def run(*command, cwd=None, capture=False):
    if not capture:
        # Only the result's path goes to standard output.
        return subprocess.run(command, cwd=cwd, check=True, stdout=sys.stderr)
    return subprocess.run(command, cwd=cwd, check=True, text=True, stdout=subprocess.PIPE).stdout


def cache_folder():
    if os.environ.get("TETHER_SWIFTUI_CACHE"):
        return Path(os.environ["TETHER_SWIFTUI_CACHE"]).resolve()
    base = Path.home() / "Library/Caches" if sys.platform == "darwin" else Path(
        os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "tether" / "swiftui-web"


def swift_sources(source):
    """The app's Swift files as {path relative to the app: file}. Never a package manifest."""
    if source.is_file():
        if source.suffix != ".swift" or source.name == "Package.swift":
            raise ValueError("Pass one Swift file or the source folder of one app target.")
        return {Path(source.name): source}
    files = {}
    for path in sorted(source.rglob("*.swift")):
        relative = path.relative_to(source)
        if SKIPPED.intersection(relative.parts) or not path.is_file():
            continue
        if relative == Path("Package.swift"):
            raise ValueError(f"{source} is a package. Pass the folder of its app target.")
        # A package in the app's own folder is one of its packages, and not its source.
        if not any((source / folder / "Package.swift").is_file() for folder in relative.parents if folder != Path(".")):
            files[relative] = path
    if not files:
        raise ValueError(f"There are no Swift files in {source}.")
    return files


def read_source(path, c_modules=frozenset()):
    """A Swift file as Xcode compiles it for an iPhone simulator. Here `os(iOS)` would be false, because
    the code becomes WebAssembly. Every line stays where it is. A file without an interface that uses one
    of `c_modules` stays as it is: their headers see no Apple platform, and both have to agree."""
    text = path.read_bytes().replace(*AMENDED.get(path.name, (b"", b"")))
    for known, instead in WITHOUT_OBJC:
        text = known.sub(instead, text)
    imported = set(IMPORT.findall(text.decode(errors="replace")))
    if imported & c_modules and not imported & {"SwiftUI", "UIKit"}:
        return text
    false = [TESTING, *(names for module, names in ONLY_WITH.items() if module in imported)]
    for known, value in (SIMULATOR, b"true"), *((names, b"false") for names in false):
        text = CONDITION.sub(lambda line: known.sub(lambda name: value.ljust(len(name[0])), line[0]), text)
    return text


# What Xcode writes for a target beside its source: the names of its colors and images, and the classes
# of its Core Data models. The runtime has a tool for each. Tool: options, whether it is told the name of
# the module, and the kinds of files it reads.
GENERATORS = {"AssetSymbolsGen": (["--extensions"], False, {".xcassets"}),
              "CoreDataModelGen": ([], True, {".xcdatamodeld", ".xcdatamodel", ".xcmappingmodel"})}
COLORS = re.compile(r"^[ \t]*(?:\w+\s+)*extension\s+(?:SwiftUI\.)?(?:Color|ShapeStyle)\b[^{]*\{", re.M)
BRACE = re.compile(r"[{}]")
STATIC = re.compile(r"\bstatic\s+(?:let|var)\s+`?(\w+)")


def own_colors(text):
    """The names that a source file gives to colors itself."""
    names = set()
    for start in COLORS.finditer(text):
        end, depth = start.end(), 1
        for brace in BRACE.finditer(text, start.end()):
            end, depth = brace.start(), depth + (1 if brace[0] == "{" else -1)
            if not depth:
                break
        names.update(STATIC.findall(text, start.end(), end))
    return names


def generator(runtime, name):
    """One of these tools, compiled once for this computer."""
    tool = cache_folder() / "tools" / RUNTIME_COMMIT / name
    if not tool.is_file():
        tool.parent.mkdir(parents=True, exist_ok=True)
        sdk = ["-sdk", run("xcrun", "--sdk", "macosx", "--show-sdk-path", capture=True).strip()] if sys.platform == "darwin" else []
        with tempfile.TemporaryDirectory(dir=tool.parent) as work:
            run("swiftc", *sdk, str(runtime / "Sources" / name / "main.swift"), "-o", str(Path(work) / name))
            (Path(work) / name).rename(tool)
    return tool


def generated_sources(runtime, source, files, folder, module="PreviewApp"):
    """Like `swift_sources`, for what Xcode adds to the app. It is written to `folder`."""
    made = {}
    for name, (options, named, kinds) in GENERATORS.items() if source.is_dir() else ():
        found = sorted(path for path in source.rglob("*") if path.suffix in kinds and path.parent.suffix not in kinds
                       and not SKIPPED.intersection(path.relative_to(source).parts))
        if not found:
            continue
        path = folder / f"Tether{name}.swift"
        folder.mkdir(parents=True, exist_ok=True)
        run(str(generator(runtime, name)), *options, str(path), *([module] if named else []), *map(str, found))
        made[Path(path.name)] = path
    symbols = made.get(Path("TetherAssetSymbolsGen.swift"))
    if symbols:
        # An app may have its own `Color.brand` for the catalog's color of that name.
        own = set().union(*(own_colors(path.read_text(errors="replace")) for path in files.values()))
        text = symbols.read_text()
        symbols.write_text(re.sub(r"^ *static var `?(\w+)`?: SwiftUI\.Color .*\n",
                                  lambda line: "" if line[1] in own else line[0], text, flags=re.M))
    return made


def check_entry(files):
    # `main.swift` or one @main type. Two usually means tests or a second target came along.
    entries = [str(name) for name, path in files.items()
               if re.search(r"^\s*@main\b", path.read_text(errors="replace"), re.M)]
    if len(entries) > 1:
        raise ValueError("More than one @main: " + ", ".join(entries) + ". Pass one app target's folder.")
    if not entries and Path("main.swift") not in files:
        raise ValueError("The source has no @main App.")


def sync(files, target, c_modules=frozenset()):
    """Copy only what changed, so that SwiftPM rebuilds only that."""
    target.mkdir(parents=True, exist_ok=True)
    for path in sorted(target.rglob("*"), reverse=True):
        if path.is_dir():
            if not any(path.iterdir()):
                path.rmdir()
        elif path.relative_to(target) not in files:
            path.unlink()
    for name, path in files.items():
        data, copy = read_source(path, c_modules), target / name
        if not copy.is_file() or copy.read_bytes() != data:
            copy.parent.mkdir(parents=True, exist_ok=True)
            copy.write_bytes(data)


def needed_frameworks(files):
    """The ones of `FRAMEWORKS` that the source imports, so that a page has no others."""
    imported = {name for path in files.values() for name in IMPORT.findall(path.read_text(errors="replace"))}
    return {PRODUCTS.get(name, name) for name in imported} & set(FRAMEWORKS)


def manifest(runtime, traits, frameworks=(), modules=(), settings=()):
    """`modules` are the targets of the app's packages, and `settings` are the app's own (packages.py)."""
    def listed(package):
        names = [name for name, packages in traits.items() if package in packages]
        return ", traits: " + json.dumps(names) if names else ""
    def needs(frameworks, names):
        only = {"Shadows": ", condition: .when(platforms: [.wasi])"}
        products = [("SwiftUI", "SwiftUIWeb"), ("Foundation", "Shadows"), ("Combine", "Shadows"),
                    *((name, FRAMEWORKS[name]) for name in sorted(frameworks))]
        return "".join(f'                .product(name: "{name}", package: "{package}"{only.get(package, "")}),\n'
                       for name, package in products) + "".join(f'                "{name}",\n' for name in names)
    def written(settings):
        known = {"define": ".define(%s)", "headerSearchPath": ".headerSearchPath(%s)",
                 "enableUpcomingFeature": ".enableUpcomingFeature(%s)", "enableExperimentalFeature": ".enableExperimentalFeature(%s)",
                 "defaultIsolation": '.unsafeFlags(["-default-isolation", %s])'}
        return [known[kind] % json.dumps(value) for kind, value in settings if kind in known]
    def target(module):
        settings = written(module.settings)
        if module.is_c:
            parts = f"sources: {json.dumps(list(map(str, module.parts)))}, " if module.parts else ""
            return C_TARGET % {"name": module.name, "needs": ", ".join(f'"{name}"' for name in module.needs),
                               "parts": parts, "headers": module.headers, "settings": ", ".join(settings)}
        settings.append(f".unsafeFlags({json.dumps(IMPLICIT)})")
        return SWIFT_TARGET % {"name": module.name, "needs": needs(needed_frameworks(module.files), module.needs),
                               "settings": "".join(", " + text for text in settings)}
    return MANIFEST % {
        "runtime": json.dumps(str(runtime)), "shadows": json.dumps(str(runtime / "Packages/Shadows")),
        "ui_traits": listed("SwiftUIWeb"), "shadow_traits": listed("Shadows"),
        "needs": needs(frameworks, [module.name for module in modules]), "packages": "".join(map(target, modules)),
        "settings": "".join(", " + text for text in written(settings)),
    }


# Optional parts of the runtime, and its packages that take each one.
TRAITS = {"CoreData": ("SwiftUIWeb", "Shadows"), "DecimalFormatting": ("Shadows", "SwiftUIWeb"),
          "FoundationFormats": ("SwiftUIWeb",), "ImageWriting": ("SwiftUIWeb",)}


def needed_traits(runtime, source):
    """Optional parts of the runtime the source uses, as its own detection script lists them."""
    output = run(sys.executable, "-I", str(runtime / "Tools/Traits/traits.py"), str(source), capture=True)
    return {line: TRAITS[line] for line in output.splitlines() if line in TRAITS}


def fetch_runtime(cache):
    folder = cache / RUNTIME_COMMIT
    if not (folder / "Package.swift").is_file():
        cache.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache) as work:
            clone = Path(work) / "runtime"
            run("git", "init", "--quiet", str(clone))
            run("git", "fetch", "--quiet", "--depth", "1", RUNTIME_URL, RUNTIME_COMMIT, cwd=clone)
            run("git", "checkout", "--quiet", "--detach", RUNTIME_COMMIT, cwd=clone)
            clone.rename(folder)
    # The commit is the checksum: a cache that was changed by hand is not used.
    if (run("git", "rev-parse", "HEAD", cwd=folder, capture=True).strip() != RUNTIME_COMMIT
            or run("git", "status", "--porcelain", "--untracked-files=no", cwd=folder, capture=True)):
        raise ValueError(f"{folder} was changed. Delete that folder to fetch it again.")
    return folder


def patched_files(pinned):
    """The files that the patch changes, by their path in the runtime, with what they have after it."""
    names = re.findall(r"^\+\+\+ b/(.+)$", RUNTIME_PATCH.read_text(), re.M)
    with tempfile.TemporaryDirectory() as work:
        for name in names:
            (Path(work) / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(pinned / name, Path(work) / name)
        # A repository of its own, or Git could take the paths for ones of a folder around it.
        run("git", "init", "--quiet", work)
        run("git", "apply", str(RUNTIME_PATCH), cwd=work)
        return {name: (Path(work) / name).read_text() for name in names}


def copy_runtime(pinned, copy, texts):
    """The pinned runtime in another folder, with these files in place of its own."""
    if not copy.exists():
        copy.parent.mkdir(parents=True, exist_ok=True)
        run("git", "clone", "--quiet", str(pinned), str(copy))
    for name, text in texts.items():
        # Only a file that differs, so that only what depends on it is compiled again.
        if not (copy / name).is_file() or (copy / name).read_text() != text:
            (copy / name).parent.mkdir(exist_ok=True)
            (copy / name).write_text(text)
    return copy


def patched_runtime(cache):
    """The runtime that `build` compiles an app with. Another patch gets another copy, because the
    compiler does not always see what a changed type means for files that stay as they were."""
    pinned = fetch_runtime(cache)
    key = hashlib.sha256(RUNTIME_PATCH.read_bytes()).hexdigest()[:16]
    return copy_runtime(pinned, cache / f"{RUNTIME_COMMIT}-{key}", patched_files(pinned))


def check_tools():
    if not shutil.which("swift"):
        raise ValueError("Swift is not installed. On Linux, run Tools/tether-preview/swiftui/setup-linux.sh.")
    if f"Swift version {SWIFT_VERSION} " not in run("swift", "--version", capture=True):
        raise ValueError(f"Swift {SWIFT_VERSION} from swift.org is needed. The WebAssembly SDK works with "
                         "no other version, and Xcode's Swift cannot use it.")
    if not (HERE / "node_modules/.bin/esbuild").exists():
        raise ValueError(f"Run npm ci --ignore-scripts --prefix {HERE}")
    if SDK not in run("swift", "sdk", "list", capture=True).split():
        run("swift", "sdk", "install", SDK_URL, "--checksum", SDK_SHA256)


def compile_app(runtime, project, debug, options=()):
    command = ["swift", "package", "--disable-sandbox", "--swift-sdk", SDK, "--scratch-path", ".build/wasm"]
    if debug:
        command += [*options, "js", "--debug-info-format", "none"]
    else:
        # Drop the public declarations that the app never calls.
        command += ["-c", "release", "-Xswiftc", "-Osize", "-Xswiftc", "-Xfrontend",
                    "-Xswiftc", "-internalize-at-link", "js"]
    run(*command, "--product", "PreviewApp", cwd=project)
    return project / ".build/wasm/plugins/PackageToJS/outputs/Package"


def strip(wasm):
    """Leave out names and other custom sections. The engine only reads target_features."""
    def number(at):
        value = shift = 0
        while True:
            byte = wasm[at]
            value |= (byte & 0x7F) << shift
            at, shift = at + 1, shift + 7
            if byte < 0x80:
                return value, at

    result, at = [wasm[:8]], 8
    while at < len(wasm):
        size, body = number(at + 1)
        length, name = number(body)
        if wasm[at] != 0 or wasm[name:name + length] == b"target_features":
            result.append(wasm[at:body + size])
        at = body + size
    if at != len(wasm):
        raise ValueError("The WebAssembly module is cut short.")
    return b"".join(result)


def data_url(path):
    mime = {".heic": "image/heic", ".otf": "font/otf", ".ttf": "font/ttf"}.get(
        path.suffix.lower()) or mimetypes.guess_type(path.name)[0] or "application/octet-stream"
    return f"data:{mime};base64," + base64.b64encode(path.read_bytes()).decode()


def embed_assets(manifest, folder):
    """Point each image and font in the asset manifest at its own bytes."""
    root = folder.resolve()

    def embed(entry):
        path = (root / entry["file"]).resolve()
        if root not in path.parents:
            raise ValueError("An asset is outside its catalog: " + entry["file"])
        entry["file"] = data_url(path)

    for image in manifest.get("images", {}).values():
        for variant in image["variants"]:
            if variant.get("file"):
                embed(variant)
    for font in manifest.get("fonts", {}).values():
        embed(font)
    manifest["base"] = ""
    return manifest


def no_assets(runtime):
    """What a page has beside its app's own assets."""
    symbols = runtime / "Fixtures/Goldens/symbol/metrics-full.txt"
    return {"manifest": {"version": 1, "images": {}, "colors": {}, "data": {}, "fonts": {}, "base": ""},
            "files": {"symbol-metrics.txt": symbols.read_text()}}


def read_assets(runtime, source, work, modules=()):
    """The images, colors, fonts, strings and other files of an app and the targets of its packages. Of two
    with the same name the page has the app's."""
    from packages import content, has_assets, resources
    assets = no_assets(runtime)
    for number, folder in enumerate([source, *(module.folder for module in modules if not module.is_c)]):
        if not folder.is_dir() or number and not has_assets(folder):
            continue
        place = work / str(number)
        run(sys.executable, "-I", str(runtime / "scripts/assets.py"), str(folder),
            "--json", str(work / "assets.json"), "--out", str(place))
        place.mkdir(exist_ok=True)
        found = embed_assets(json.loads((work / "assets.json").read_text()), place)
        for kind, items in found.items():
            kept = assets["manifest"].get(kind)
            if isinstance(items, dict):
                assets["manifest"][kind] = {**items, **(kept or {})}
            elif isinstance(items, list):
                assets["manifest"][kind] = sorted({*(kept or []), *items})
            else:
                assets["manifest"][kind] = kept or items
    files = {}
    for found in [resources(source) if source.is_dir() else {}, *(module.resources for module in modules)]:
        for name, path in found.items():
            files.setdefault(name, []).append(path)
    # What the app's `Bundle` has (host.js).
    assets["manifest"]["resources"] = sorted(files)
    assets["manifest"]["contents"] = {name: base64.b64encode(content(name, files[name])).decode() for name in sorted(files)}
    return assets


def licenses(runtime, kit):
    modules = HERE / "node_modules/@bjorn3/browser_wasi_shim"
    parts = [("SwiftUIWeb, with changes by Tether", runtime / "NOTICE"), ("SwiftUIWeb", runtime / "LICENSE"), ("JavaScriptKit", kit)]
    parts += [("browser_wasi_shim", path) for path in sorted(modules.glob("LICENSE*"))]
    texts = [f"{name}\n\n{path.read_text().strip()}" for name, path in parts]
    texts.append("Swift standard library\n\nhttps://www.swift.org/LICENSE.txt\n"
                 "Apache License 2.0 with Runtime Library Exception")
    texts.append("Lucide icons, drawn in place of SF Symbols\n\nhttps://lucide.dev/license (ISC License)")
    return "\n\n----\n\n".join(texts)


def bundle_script(package, hot=False):
    return run(str(HERE / "node_modules/.bin/esbuild"), str(HERE / "host.js"), "--bundle", "--minify",
               "--format=esm", "--log-level=error", f"--define:HOT={json.dumps(hot)}", f"--alias:swiftui-app={package / 'index.js'}",
               f"--alias:@bjorn3/browser_wasi_shim={HERE / 'node_modules/@bjorn3/browser_wasi_shim'}",
               capture=True)


def pack(wasm, level=9):
    return base64.b64encode(gzip.compress(wasm, level, mtime=0)).decode()


def page(title, script, wasm, assets, notices):
    """One file with nothing to fetch. Each part is made safe for the element that holds it. `wasm`
    is packed."""
    parts = {
        "title": html.escape(title),
        "assets": json.dumps(assets, separators=(",", ":")).replace("<", "\\u003c"),
        "wasm": wasm,
        "licenses": notices.replace("</script", "<\\/script").replace("<!--", "<\\!--"),
        "elements": (HERE.parent / "accessibility.js").read_text().strip(),
        "script": script.replace("</script", "<\\/script").replace("<!--", "\\x3C!--"),
    }
    template = (HERE / "shell.html").read_text()
    return re.sub(r"\{\{(\w+)\}\}", lambda match: parts[match[1]], template).encode()


def build_id(viewer, notices):
    return hashlib.sha256(hashlib.sha256(viewer).digest() + hashlib.sha256(notices).digest()).hexdigest()


def store(folder, viewer, notices):
    """Keep a build under its ID. An earlier build stays available until the new one works."""
    token = build_id(viewer, notices)
    folder.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder) as work:
        ready = Path(work) / "build"
        ready.mkdir(mode=0o700)
        (ready / "index.html").write_bytes(viewer)
        (ready / "licenses.txt").write_bytes(notices)
        if not (folder / token).exists():
            ready.rename(folder / token)
    return token


def load(folder, token):
    if not re.fullmatch("[0-9a-f]{64}", token):
        raise ValueError("Expected a 64-character build ID.")
    viewer = (folder / token / "index.html").read_bytes()
    notices = (folder / token / "licenses.txt").read_bytes()
    if build_id(viewer, notices) != token:
        raise ValueError("The build changed since it was compiled. Build it again.")
    return viewer, notices


class Handler(BaseHTTPRequestHandler):
    """The two addresses Tether Preview reads. Nothing else in the cache is served."""

    def do_GET(self):
        self.answer(self.server.files.get(self.path.partition("?")[0]))

    def answer(self, item):
        self.send_response(200 if item else 404)
        data, mime = item or (b"", "text/plain")
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Security-Policy", SANDBOX)
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cache-Control", "private, no-store, no-transform")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        if self.command != "HEAD":
            try:
                self.wfile.write(data)
            except ConnectionError:
                self.close_connection = True

    def do_HEAD(self):
        self.do_GET()

    def log_message(self, *_):
        pass


def serve(token, port):
    viewer, notices = load(cache_folder() / "builds", token)
    with ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        server.files = {"/simulator": (viewer, "text/html"), "/licenses.txt": (notices, "text/plain")}
        print(f"SwiftUI preview ready on port {server.server_port}.", flush=True)
        server.serve_forever()


def export(viewer, notices, output, name, device, tether, more={}):
    """Write Tether's page around one build as plain files that any static host can serve. `more` is
    for the page (preview.ts)."""
    if not zipfile.is_zipfile(tether):
        raise ValueError(f"{tether} is missing. Run make web-preview at the root of the checkout.")
    if output.exists():
        raise ValueError(f"{output} already exists. Choose a new folder.")
    # A screen token turns on the full interface. On a server it also guards the address that
    # hosted.js answers here.
    source = {"kind": "swift", "name": name, "build": build_id(viewer, notices), "reviewToken": None,
              "device": DEVICES[device], "screenToken": "page", **more}
    with zipfile.ZipFile(tether) as bundle:
        shell = bundle.read("preview.html").decode()
        # The first element of the head, so that it runs before the page's own script.
        start = (f"<title>{html.escape(name)}</title>\n"
                 '<script type="application/json" id="source">'
                 + json.dumps(source).replace("<", "\\u003c") + "</script>\n"
                 f"<script>{(HERE / 'hosted.js').read_text()}</script>")
        shell, count = re.subn("<title>.*?</title>", lambda _: start, shell, count=1)
        if not count:
            raise ValueError(f"{tether} has no page this version can use.")
        output.mkdir(parents=True)
        for item in bundle.namelist():
            if re.fullmatch(r"assets/[\w.-]+|(THIRD-PARTY-LICENSES|LICENSE)\.txt", item):
                data = bundle.read(item)
                # Some hosts give visitors text and pictures only. hosted.js reads this back.
                if item.endswith(".bin"):
                    item, data = item + ".b64.txt", base64.b64encode(data)
                (output / item).parent.mkdir(exist_ok=True)
                (output / item).write_bytes(data)
    (output / "index.html").write_text(shell)
    (output / "app.html").write_bytes(viewer)
    (output / "licenses.txt").write_bytes(notices)


def build(source, output, name, debug):
    from packages import Packages, sources
    source = source.resolve(strict=True)
    check_tools()
    packages = Packages(source, swift_sources(source))
    files = packages.files
    check_entry(files)
    for reason in packages.problems.values():
        print(f"{reason}, so it is left out.", file=sys.stderr)
    cache = cache_folder()
    runtime = patched_runtime(cache)
    # One project for each app and configuration, so that the next build only compiles the edit.
    key = hashlib.sha256(f"{source}\n{runtime.name}\n{debug}".encode()).hexdigest()[:16]
    project = cache / "apps" / key
    files |= generated_sources(runtime, source, files, project / "Generated")
    sync(files, project / "Sources/PreviewApp")
    traits = needed_traits(runtime, source)
    c_modules = {module.name for module in packages.modules if module.is_c}
    for module in packages.modules:
        sync(sources(runtime, module, project / "Generated" / module.name), project / "Sources" / module.name, c_modules)
        traits |= needed_traits(runtime, module.folder)
    text = manifest(runtime, traits, needed_frameworks(files), packages.modules, packages.settings)
    if not (project / "Package.swift").is_file() or (project / "Package.swift").read_text() != text:
        (project / "Package.swift").write_text(text)
    package = compile_app(runtime, project, debug)
    wasm = (package / "PreviewApp.wasm").read_bytes()
    if wasm[:8] != b"\0asm\x01\0\0\0":
        raise ValueError("The compiler did not produce a WebAssembly module.")
    wasm = strip(wasm)
    with tempfile.TemporaryDirectory() as work:
        assets = read_assets(runtime, source, Path(work), packages.modules)
    notices = licenses(runtime, project / ".build/wasm/checkouts/JavaScriptKit/LICENSE") + packages.licenses()
    viewer = page(name, bundle_script(package), pack(wasm), assets, notices)
    if output:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(viewer)
    print(f"{len(viewer):,} bytes, {len(wasm):,} of WebAssembly before compression", file=sys.stderr)
    print(store(cache / "builds", viewer, notices.encode()))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    compiling = commands.add_parser("build", help="compile the app and print its build ID")
    compiling.add_argument("source", type=Path, help="one Swift file, or the source folder of one app target")
    compiling.add_argument("-o", "--output", type=Path, help="also write the page to this HTML file")
    compiling.add_argument("--name", help="page title (default: the source's name)")
    compiling.add_argument("--release", action="store_true",
                           help="optimize: a smaller page, but a first build several times slower")
    serving = commands.add_parser("serve", help="serve one build on this computer")
    serving.add_argument("build_id")
    serving.add_argument("--port", type=int, required=True)
    tether = argparse.ArgumentParser(add_help=False)
    tether.add_argument("--tether", type=Path, default=HERE.parents[2] / "build/tether-preview",
                        help="the packaged preview (default: build/tether-preview)")
    watching = commands.add_parser("watch", parents=[tether], epilog="Other options go to Tether Preview, "
                                   "such as --device iphone or --agent.",
                                   help="open the app in Tether and load each saved edit into it while it runs")
    watching.add_argument("source", type=Path, help="one Swift file, or the source folder of one app target")
    watching.add_argument("--name", help="app name (default: the source's name)")
    watching.add_argument("--runner-port", type=int, default=0, help="port for the code (default: a free one)")
    sharing = commands.add_parser("share", parents=[tether], help="write the app as a folder for a static host, "
                                  "and each later edit as data for the page that is open")
    sharing.add_argument("source", type=Path, help="one Swift file, or the source folder of one app target")
    sharing.add_argument("output", type=Path, help="a new folder, or the one that an earlier run wrote")
    sharing.add_argument("--name", help="app name in the title bar (default: the source's name)")
    sharing.add_argument("--device", choices=DEVICES, default="iphone")
    sharing.add_argument("--sent", action="store_true", help="the calls that the last run printed were all made. "
                         "Without this, they are printed again with the new ones")
    preparing = commands.add_parser("runtime", help="get the runtime that the apps in Tether share, before the first app needs it")
    preparing.add_argument("--pack", type=Path, metavar="FOLDER", help="also write it there, as the file that other computers download")
    picturing = commands.add_parser("pictures", help="write a picture of the app and of each of its previews, or only of "
                                    "those that differ from an earlier version")
    picturing.add_argument("source", type=Path, help="one Swift file, or the source folder of one app target")
    picturing.add_argument("output", type=Path, help="a new folder")
    picturing.add_argument("--before", type=Path, help="the same file or folder in an earlier version")
    picturing.add_argument("--name", help="app name (default: the source's name)")
    picturing.add_argument("--device", choices=DEVICES, default="iphone")
    picturing.add_argument("--look", nargs="+", default=["light"], help="light, dark, large-text or a language such as fr")
    exporting = commands.add_parser("export", parents=[tether], help="write Tether's page around one build as a folder")
    exporting.add_argument("build_id")
    exporting.add_argument("output", type=Path, help="a folder that does not exist yet")
    exporting.add_argument("--name", default="SwiftUI", help="app name in the title bar")
    exporting.add_argument("--device", choices=DEVICES, default="iphone")
    args, options = parser.parse_known_args()
    if options and args.command != "watch":
        parser.error("unrecognized arguments: " + " ".join(options))
    try:
        if args.command == "build":
            build(args.source, args.output, args.name or args.source.resolve().stem, not args.release)
        elif args.command == "watch":
            from hot.watch import watch
            sys.exit(watch(args.source, args.name, args.runner_port, args.tether.resolve(), options))
        elif args.command == "export":
            export(*load(cache_folder() / "builds", args.build_id), args.output, args.name, args.device, args.tether)
            print(args.output)
        elif args.command == "runtime":
            from hot.runtime import Runtime
            check_tools()
            runtime = Runtime()
            if args.pack:
                print(json.dumps({"key": runtime.key, "files": runtime.pack(args.pack)}))
        elif args.command == "pictures":
            from pictures.take import take
            print(json.dumps(take(args.source, args.output, args.before, args.name, args.device, args.look), indent=1))
        elif args.command == "share":
            from hot.share import share
            share(args.source, args.output.absolute(), args.name, args.device, args.tether, args.sent)
        else:
            serve(args.build_id, args.port)
    except (ValueError, OSError) as error:
        parser.exit(1, f"SwiftUI preview: {error}\n")
    except subprocess.CalledProcessError as error:
        parser.exit(1, f"SwiftUI preview: {Path(error.cmd[0]).name} failed. Earlier builds are unchanged.\n")
    except KeyboardInterrupt:
        parser.exit(130)


if __name__ == "__main__":
    main()
