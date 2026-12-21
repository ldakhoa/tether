#!/usr/bin/env python3
"""Build and install the benchmark fixture apps. Python 3.9+, Xcode and (for Android) the SDK.

    python3 Tools/AutomationBench/build_fixtures.py ios [--install UDID] [--only swiftui,uikit,web]
    python3 Tools/AutomationBench/build_fixtures.py android [--install SERIAL] [--only compose,views,webview]
    python3 Tools/AutomationBench/build_fixtures.py server NAME

Everything is written to `Tools/AutomationBench/build/` (ignored by git). The native iOS fixtures
are compiled with `swiftc` into bare `.app` bundles, as `Tools/TapTiming` does.
"""
import argparse
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILD = HERE / "build"
IOS = HERE / "fixtures" / "ios"
MANIFEST = json.loads((HERE / "apps.json").read_text())

# Each native iOS fixture: module name, source folder.
IOS_NATIVE = {"swiftui": ("BenchSwiftUI", "SwiftUI"), "uikit": ("BenchUIKit", "UIKit"), "web": ("BenchWeb", "Web")}


ORIENTATIONS = ["UIInterfaceOrientationPortrait", "UIInterfaceOrientationPortraitUpsideDown",
                "UIInterfaceOrientationLandscapeLeft", "UIInterfaceOrientationLandscapeRight"]


def run(*args, **kwargs):
    print("+", " ".join(str(a) for a in args), flush=True)
    return subprocess.run([str(a) for a in args], check=True, **kwargs)


def bundle_of(app_id):
    return next(a["bundle"] for a in MANIFEST["apps"] if a["id"] == app_id)


def build_ios_native(app_id):
    module, folder = IOS_NATIVE[app_id]
    out = BUILD / "ios" / f"{module}.app"
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    swiftui = app_id == "swiftui"
    scene = {"UISceneConfigurationName": "Default", "UISceneDelegateClassName": f"{module}.SceneDelegate"}
    plist = {
        "CFBundleIdentifier": bundle_of(app_id),
        "CFBundleExecutable": module,
        "CFBundleName": module,
        "CFBundleVersion": "1",
        "CFBundleShortVersionString": "1.0",
        "CFBundlePackageType": "APPL",
        "UILaunchScreen": {},
        # iPhone and iPad, every orientation: the suite runs on both and in landscape, and an
        # iPhone-only or portrait-only app would be letterboxed or stay upright there.
        "UIDeviceFamily": [1, 2],
        "CFBundleSupportedPlatforms": ["iPhoneSimulator"],
        "MinimumOSVersion": "26.0",
        "UISupportedInterfaceOrientations": ORIENTATIONS,
        "UISupportedInterfaceOrientations~ipad": ORIENTATIONS,
    }
    if not swiftui:
        plist["UIApplicationSceneManifest"] = {
            "UIApplicationSupportsMultipleScenes": False,
            "UISceneConfigurations": {"UIWindowSceneSessionRoleApplication": [scene]},
        }
    (out / "Info.plist").write_bytes(plistlib.dumps(plist))
    sources = sorted((IOS / folder).glob("*.swift")) + sorted((IOS / "Shared").glob("*.swift"))
    run("xcrun", "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-j", "4", "-swift-version", "5",
        "-target", "arm64-apple-ios26.0-simulator", "-module-name", module, *sources, "-o", out / module)
    run("codesign", "--force", "--sign", "-", "--timestamp=none", out)
    return out


def node_bin():
    """A Node new enough for the React Native tools (22.11 or newer): `TETHER_BENCH_NODE`, then the PATH, then Homebrew's."""
    for candidate in (os.environ.get("TETHER_BENCH_NODE"), shutil.which("node"), "/opt/homebrew/bin/node"):
        if not candidate or not Path(candidate).exists():
            continue
        out = subprocess.run([candidate, "-p", "process.versions.node"], capture_output=True, text=True).stdout.strip()
        parts = [int(x) for x in out.split(".")[:2] if x.isdigit()]
        if len(parts) == 2 and tuple(parts) >= (22, 11):
            return Path(candidate)
    sys.exit("React Native needs Node 22.11 or newer; set TETHER_BENCH_NODE to one.")


def build_ios_rn():
    """Generate a React Native project with the official CLI in the ignored build folder, put our App.tsx in
    it, and build a Release simulator app (the JavaScript bundle is embedded, so no Metro is needed)."""
    node = node_bin()
    env = {**os.environ, "PATH": f"{node.parent}:{os.environ['PATH']}", "CI": "1"}
    root = BUILD / "rn"
    project = root / "BenchRN"
    root.mkdir(parents=True, exist_ok=True)
    if not project.exists():
        run("npx", "--yes", "@react-native-community/cli@latest", "init", "BenchRN", "--skip-install",
            "--skip-git-init", "--pm", "npm", cwd=root, env=env)
        package = json.loads((project / "package.json").read_text())
        package["dependencies"].pop("react-native-safe-area-context", None)  # not used; its podspec needs a newer CocoaPods
        (project / "package.json").write_text(json.dumps(package, indent=2) + "\n")
        run("npm", "install", "--no-audit", "--no-fund", cwd=project, env=env)
        run("npx", "react-native", "spm", "add", "--deintegrate", cwd=project, env=env)
        pbx = project / "ios" / "BenchRN.xcodeproj" / "project.pbxproj"
        pbx.write_text(pbx.read_text().replace(
            '"org.reactjs.native.example.$(PRODUCT_NAME:rfc1034identifier)"', bundle_of("rn")))
    shutil.copy(HERE / "fixtures" / "react-native" / "App.tsx", project / "App.tsx")
    # The template's iPhone app stays upright; let it turn like the other fixtures.
    info_path = project / "ios" / "BenchRN" / "Info.plist"
    info = plistlib.loads(info_path.read_bytes())
    info["UISupportedInterfaceOrientations"] = ORIENTATIONS
    info["UISupportedInterfaceOrientations~ipad"] = ORIENTATIONS
    info_path.write_bytes(plistlib.dumps(info))
    derived = root / "derived"
    run("xcodebuild", "-jobs", "8", "-project", project / "ios" / "BenchRN.xcodeproj", "-scheme", "BenchRN",
        "-configuration", "Release", "-sdk", "iphonesimulator", "-destination", "generic/platform=iOS Simulator",
        "-derivedDataPath", derived, "CODE_SIGNING_ALLOWED=NO", "build", env=env)
    out = BUILD / "ios" / "BenchRN.app"
    if out.exists():
        shutil.rmtree(out)
    shutil.copytree(derived / "Build" / "Products" / "Release-iphonesimulator" / "BenchRN.app", out, symlinks=True)
    run("codesign", "--force", "--deep", "--sign", "-", "--timestamp=none", out)
    return out


def flutter_env():
    """Environment that keeps Flutter's configuration and package cache inside the build folder."""
    home = BUILD / "flutter-home"
    (home / "config").mkdir(parents=True, exist_ok=True)
    (home / "pub").mkdir(parents=True, exist_ok=True)
    return {**os.environ, "XDG_CONFIG_HOME": str(home / "config"), "PUB_CACHE": str(home / "pub"),
            "FLUTTER_SUPPRESS_ANALYTICS": "true", "CI": "true"}


def flutter_sdk():
    """The Flutter SDK, cloned (shallow) into the ignored build folder the first time; nothing is installed."""
    sdk = BUILD / "flutter-sdk"
    if not (sdk / "bin" / "flutter").exists():
        run("git", "clone", "--depth", "1", "-b", "stable", "https://github.com/flutter/flutter.git", sdk)
    return sdk / "bin" / "flutter"


def build_ios_flutter():
    flutter = flutter_sdk()
    env = flutter_env()
    root = BUILD / "flutter"
    project = root / "flutterapp"
    root.mkdir(parents=True, exist_ok=True)
    if not project.exists():
        run(flutter, "--suppress-analytics", "create", "--platforms", "ios", "--org", "com.example.bench",
            "--project-name", "flutterapp", project, env=env)
        pbx = project / "ios" / "Runner.xcodeproj" / "project.pbxproj"
        pbx.write_text(pbx.read_text().replace("com.example.bench.flutterapp", bundle_of("flutter")))
    shutil.copy(HERE / "fixtures" / "flutter" / "main.dart", project / "lib" / "main.dart")
    # Flutter has no release or profile mode for simulators, so this is a debug (JIT) build; the report says so.
    run(flutter, "build", "ios", "--simulator", "--debug", "--no-codesign", cwd=project, env=env)
    out = BUILD / "ios" / "BenchFlutter.app"
    if out.exists():
        shutil.rmtree(out)
    shutil.copytree(project / "build" / "ios" / "iphonesimulator" / "Runner.app", out, symlinks=True)
    run("codesign", "--force", "--deep", "--sign", "-", "--timestamp=none", out)
    return out


IOS_GENERATED = {"rn": build_ios_rn, "flutter": build_ios_flutter}


def ios(args):
    only = args.only.split(",") if args.only else list(IOS_NATIVE)
    for app_id in only:
        if app_id in IOS_GENERATED:
            app = IOS_GENERATED[app_id]()
        elif app_id in IOS_NATIVE:
            app = build_ios_native(app_id)
        else:
            sys.exit(f"unknown iOS fixture {app_id}")
        if args.install:
            run("xcrun", "simctl", "install", args.install, app)


# Android fixtures built without Gradle: aapt2, javac and d8, as Tools/LakesideDemo/build-android.sh does.
ANDROID = HERE / "fixtures" / "android"
ANDROID_NATIVE = {"views": "com.example.bench.views", "webview": "com.example.bench.webview"}
MIN_SDK, TARGET_SDK = 29, 35


def android_sdk():
    for candidate in (os.environ.get("ANDROID_HOME"), os.environ.get("ANDROID_SDK_ROOT"),
                      str(Path.home() / "Library" / "Android" / "sdk")):
        if candidate and (Path(candidate) / "platforms").is_dir() and (Path(candidate) / "build-tools").is_dir():
            return Path(candidate)
    sys.exit("No Android SDK found (ANDROID_HOME, ANDROID_SDK_ROOT or ~/Library/Android/sdk).")


def newest(paths):
    def key(path):
        return [int(part) if part.isdigit() else 0 for part in re.split(r"[.-]", path.name)]
    return sorted(paths, key=key)[-1]


def platform_jar(sdk):
    """android.jar of the platform the fixtures target, or the newest numbered one that is not older."""
    exact = sdk / "platforms" / f"android-{TARGET_SDK}" / "android.jar"
    if exact.exists():
        return exact
    jars = [p for p in (sdk / "platforms").glob("android-*/android.jar")
            if re.fullmatch(r"android-\d+", p.parent.name) and int(p.parent.name[8:]) >= MIN_SDK]
    if not jars:
        sys.exit(f"No Android platform {MIN_SDK} or newer in {sdk}/platforms.")
    return sorted(jars, key=lambda p: int(p.parent.name[8:]))[-1]


def java_home():
    candidates = [os.environ.get("JAVA_HOME"), "/Applications/Android Studio.app/Contents/jbr/Contents/Home"]
    try:
        candidates.append(subprocess.check_output(["/usr/libexec/java_home"], text=True).strip())
    except (OSError, subprocess.CalledProcessError):
        pass
    for candidate in candidates:
        if candidate and (Path(candidate) / "bin" / "javac").exists():
            return Path(candidate)
    sys.exit("No JDK found (JAVA_HOME, Android Studio's runtime or /usr/libexec/java_home).")


def debug_keystore():
    """The Android debug key if the machine has one, else a throwaway one in the build folder."""
    keystore = Path.home() / ".android" / "debug.keystore"
    if keystore.exists():
        return keystore
    keystore = BUILD / "android" / "debug.keystore"
    if not keystore.exists():
        keystore.parent.mkdir(parents=True, exist_ok=True)
        run(java_home() / "bin" / "keytool", "-genkeypair", "-keystore", keystore, "-storepass", "android",
            "-keypass", "android", "-alias", "androiddebugkey", "-keyalg", "RSA", "-keysize", "2048",
            "-validity", "10000", "-dname", "CN=Android Debug,O=Android,C=US", stdout=subprocess.DEVNULL)
    return keystore


def build_android_native(flavour):
    package = ANDROID_NATIVE[flavour]
    sdk = android_sdk()
    android_jar = platform_jar(sdk)
    tools = newest(list((sdk / "build-tools").iterdir()))
    jdk = java_home()
    work = BUILD / "android" / flavour
    if work.exists():
        shutil.rmtree(work)
    for sub in ("res", "gen", "classes", "dex", "assets"):
        (work / sub).mkdir(parents=True)
    shutil.copytree(ANDROID / "res", work / "res", dirs_exist_ok=True)
    if flavour == "webview":
        shutil.copytree(ANDROID / "assets", work / "assets", dirs_exist_ok=True)
    manifest = (ANDROID / "AndroidManifest.xml").read_text().replace(
        '<manifest xmlns:android="http://schemas.android.com/apk/res/android"',
        f'<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}"')
    (work / "AndroidManifest.xml").write_text(manifest)
    run(tools / "aapt2", "compile", "--dir", work / "res", "-o", work / "resources.zip")
    run(tools / "aapt2", "link", "-I", android_jar, "--manifest", work / "AndroidManifest.xml", "-A", work / "assets",
        "--debug-mode", "--min-sdk-version", MIN_SDK, "--target-sdk-version", TARGET_SDK, "--version-code", 1,
        "--version-name", "1.0", "--java", work / "gen", "--custom-package", "com.example.bench",
        "-o", work / "unsigned.apk", work / "resources.zip")
    sources = sorted((ANDROID / "src").rglob("*.java")) + sorted((work / "gen").rglob("*.java"))
    run(jdk / "bin" / "javac", "--release", "11", "-encoding", "UTF-8", "-Xlint:all,-deprecation,-options",
        "-cp", android_jar, "-d", work / "classes", *sources)
    classes = sorted((work / "classes").rglob("*.class"))
    run(tools / "d8", "--release", "--min-api", MIN_SDK, "--lib", android_jar, "--output", work / "dex", *classes)
    shutil.copy(work / "unsigned.apk", work / "with-code.apk")
    run("zip", "-q", "-X", "-j", work / "with-code.apk", work / "dex" / "classes.dex")
    run(tools / "zipalign", "-f", "-p", "4", work / "with-code.apk", work / "aligned.apk")
    apk = BUILD / "android" / f"Bench-{flavour}.apk"
    run(tools / "apksigner", "sign", "--ks", debug_keystore(), "--ks-pass", "pass:android", "--ks-key-alias",
        "androiddebugkey", "--key-pass", "pass:android", "--out", apk, work / "aligned.apk")
    apk.with_suffix(".apk.idsig").unlink(missing_ok=True)
    return apk


def gradle_bin():
    """A Gradle 9 launcher: $GRADLE, `gradle` on the PATH, or a distribution another project already downloaded."""
    found = os.environ.get("GRADLE") or shutil.which("gradle")
    if found:
        return Path(found)
    local = sorted((Path.home() / ".gradle" / "wrapper" / "dists").glob("gradle-9*/*/gradle-*/bin/gradle"))
    if not local:
        sys.exit("No Gradle found: set GRADLE to a Gradle 9 launcher or put one on the PATH.")
    return local[-1]


def build_android_compose():
    """Builds the Jetpack Compose fixture with Gradle, keeping its caches in the ignored build folder."""
    work = BUILD / "android" / "compose"
    if work.exists():
        shutil.rmtree(work)
    shutil.copytree(ANDROID / "compose", work)
    # The event log is shared with the Views fixture.
    java = work / "app" / "src" / "main" / "java" / "com" / "example" / "bench"
    java.mkdir(parents=True)
    shutil.copy(ANDROID / "src" / "com" / "example" / "bench" / "BenchLog.java", java / "BenchLog.java")
    home = BUILD / "gradle-home"
    env = dict(os.environ, GRADLE_USER_HOME=str(home), ANDROID_USER_HOME=str(home / "android"),
               ANDROID_HOME=str(android_sdk()), JAVA_HOME=str(java_home()))
    run(gradle_bin(), "--no-daemon", "--console=plain", "-p", work, ":app:assembleRelease", env=env)
    apk = BUILD / "android" / "Bench-compose.apk"
    shutil.copy(work / "app" / "build" / "outputs" / "apk" / "release" / "app-release.apk", apk)
    return apk


def android(args):
    only = args.only.split(",") if args.only else [*ANDROID_NATIVE, "compose"]
    for flavour in only:
        if flavour == "compose":
            apk = build_android_compose()
        elif flavour in ANDROID_NATIVE:
            apk = build_android_native(flavour)
        else:
            sys.exit(f"unknown Android fixture {flavour}")
        if args.install:
            run("adb", "-s", args.install, "install", "-r", "-t", apk)


def server(args):
    """Build this checkout's standalone server and keep its whole `bin` folder as build/servers/NAME.
    The host finds its helpers (the Android agent above all) beside its executable, so a server
    copied file by file measures the fallbacks instead."""
    if not re.fullmatch(r"[A-Za-z0-9._-]+", args.name):
        sys.exit("give the server a plain name, such as before or after")
    root = HERE.parent.parent
    run(root / "Scripts" / "build-standalone.sh", "--cli-only", cwd=root, env=dict(os.environ, JOBS=os.environ.get("JOBS", "8")))
    source = root / "build" / "standalone" / "bin"
    out = BUILD / "servers" / args.name
    if out.exists():
        shutil.rmtree(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(source, out, symlinks=True)
    if not (out / "TetherAndroidAgent.dex").is_file():
        sys.exit(f"{out} has no TetherAndroidAgent.dex (it needs an Android SDK and a JDK): "
                 "Android runs would measure uiautomator, so bench.py refuses them")
    print(f"server at {out}: --mcp {args.name}={out / 'tether-mcp'} --daemon {args.name}={out / 'tether-daemon'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="platform", required=True)
    for name, fn in (("ios", ios), ("android", android)):
        p = sub.add_parser(name)
        p.add_argument("--install", metavar="DEVICE", help="simulator UDID or adb serial to install onto")
        p.add_argument("--only", help="comma-separated fixture ids")
        p.set_defaults(fn=fn)
    p = sub.add_parser("server", help="build this checkout's server into build/servers/NAME")
    p.add_argument("name")
    p.set_defaults(fn=server)
    args = parser.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
