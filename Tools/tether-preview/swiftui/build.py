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
RUNTIME_COMMIT = "04671a9fe09b4c8df5e0d6b5aba94c4ef45bb279"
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
                .product(name: "SwiftUI", package: "SwiftUIWeb"),
                .product(name: "SwiftUIWebCanvas", package: "SwiftUIWeb"),
                .product(name: "Foundation", package: "Shadows", condition: .when(platforms: [.wasi])),
                .product(name: "Combine", package: "Shadows", condition: .when(platforms: [.wasi])),
            ],
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [.unsafeFlags(["-Xlinker", "-z", "-Xlinker", "stack-size=4194304"],
                                          .when(platforms: [.wasi]))]
        ),
    ]
)
"""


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
        if path.name == "Package.swift":
            raise ValueError(f"{relative} is a package manifest. Pass the app target's own folder.")
        files[relative] = path
    if not files:
        raise ValueError(f"There are no Swift files in {source}.")
    return files


def check_entry(files):
    # `main.swift` or one @main type. Two usually means tests or a second target came along.
    entries = [str(name) for name, path in files.items()
               if re.search(r"^\s*@main\b", path.read_text(errors="replace"), re.M)]
    if len(entries) > 1:
        raise ValueError("More than one @main: " + ", ".join(entries) + ". Pass one app target's folder.")
    if not entries and Path("main.swift") not in files:
        raise ValueError("The source has no @main App.")


def sync(files, target):
    """Copy only what changed, so that SwiftPM rebuilds only that."""
    target.mkdir(parents=True, exist_ok=True)
    for path in sorted(target.rglob("*"), reverse=True):
        if path.is_dir():
            if not any(path.iterdir()):
                path.rmdir()
        elif path.relative_to(target) not in files:
            path.unlink()
    for name, path in files.items():
        data, copy = path.read_bytes(), target / name
        if not copy.is_file() or copy.read_bytes() != data:
            copy.parent.mkdir(parents=True, exist_ok=True)
            copy.write_bytes(data)


def manifest(runtime, traits):
    def listed(package):
        names = [name for name, packages in traits.items() if package in packages]
        return ", traits: " + json.dumps(names) if names else ""
    return MANIFEST % {
        "runtime": json.dumps(str(runtime)), "shadows": json.dumps(str(runtime / "Packages/Shadows")),
        "ui_traits": listed("SwiftUIWeb"), "shadow_traits": listed("Shadows"),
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


def compile_app(runtime, project, debug):
    command = ["swift", "package", "--disable-sandbox", "--swift-sdk", SDK, "--scratch-path", ".build/wasm"]
    if debug:
        command += ["js", "--debug-info-format", "none"]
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


def read_assets(runtime, source, work):
    assets = no_assets(runtime)
    if source.is_dir():
        run(sys.executable, "-I", str(runtime / "scripts/assets.py"), str(source),
            "--json", str(work / "assets.json"), "--out", str(work / "assets"))
        (work / "assets").mkdir(exist_ok=True)
        assets["manifest"] = embed_assets(json.loads((work / "assets.json").read_text()), work / "assets")
    return assets


def licenses(runtime, kit):
    modules = HERE / "node_modules/@bjorn3/browser_wasi_shim"
    parts = [("SwiftUIWeb", runtime / "NOTICE"), ("SwiftUIWeb", runtime / "LICENSE"), ("JavaScriptKit", kit)]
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
    source = source.resolve(strict=True)
    files = swift_sources(source)
    check_entry(files)
    check_tools()
    cache = cache_folder()
    runtime = fetch_runtime(cache)
    # One project for each app and configuration, so that the next build only compiles the edit.
    key = hashlib.sha256(f"{source}\n{RUNTIME_COMMIT}\n{debug}".encode()).hexdigest()[:16]
    project = cache / "apps" / key
    sync(files, project / "Sources/PreviewApp")
    text = manifest(runtime, needed_traits(runtime, source))
    if not (project / "Package.swift").is_file() or (project / "Package.swift").read_text() != text:
        (project / "Package.swift").write_text(text)
    package = compile_app(runtime, project, debug)
    wasm = (package / "PreviewApp.wasm").read_bytes()
    if wasm[:8] != b"\0asm\x01\0\0\0":
        raise ValueError("The compiler did not produce a WebAssembly module.")
    wasm = strip(wasm)
    with tempfile.TemporaryDirectory() as work:
        assets = read_assets(runtime, source, Path(work))
    notices = licenses(runtime, project / ".build/wasm/checkouts/JavaScriptKit/LICENSE")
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
