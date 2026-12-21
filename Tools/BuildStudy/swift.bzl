"""SwiftPM targets for the macOS build study. App projects and signing stay in Xcode."""

load("@rules_cc//cc:objc_library.bzl", "objc_library")
load("@rules_swift//swift:swift.bzl", "swift_binary", "swift_library", "swift_test")
load("//:Tools/BuildStudy/packages.bzl", "PACKAGES")

_TEST_RPATHS = [
    "-Wl,-rpath,__BAZEL_XCODE_DEVELOPER_DIR__/Platforms/MacOSX.platform/Developer/" + directory
    for directory in ["Library/Frameworks", "Library/PrivateFrameworks", "usr/lib"]
]
_BRIDGES = ["TetherPhysicalBridge", "TetherSimulatorBridge", "FleetFileOperations", "TetherCameraFeed"]
_SERIAL = ["TetherCoreTests", "TetherRecordingTests", "TetherRemoteTests"]

def _declare(package, target):
    name = target["name"]
    kind = target["kind"]
    root = "Packages/" + package + ("/Tests/" if kind == "test" else "/Sources/") + name + "/"
    frameworks = target.get("linkedFramework", [])
    if name in _BRIDGES:
        objc_library(
            name = name,
            module_name = name,
            srcs = native.glob([root + "*.m", root + "*.h", root + "*.c"], allow_empty = True),
            hdrs = native.glob([root + "include/*.h"]),
            includes = [root + "include"],
            sdk_frameworks = frameworks,
        )
        return
    opts = ["-j2", "-swift-version", target.get("swift", "6"), "-package-name", package.lower(), "-enable-testing", "-DDEBUG", "-DSWIFT_PACKAGE"]
    if name in ["TetherCoreFFI", "TetherRemoteFFI"]:
        srcs = ["rust/" + name + ".swift"]
    else:
        opts.append("-warnings-as-errors")
        if package == "TetherRemote":
            srcs = ["//Packages/TetherRemote:" + name + "Sources"]
        else:
            srcs = native.glob([root + "**/*.swift"])
    deps = [":" + dep for dep in target["deps"] if dep != "tether-daemon"]
    linkopts = ["-Wl,-framework," + fw for fw in frameworks] + ["-l" + lib for lib in target.get("linkedLibrary", [])]
    if kind == "test":
        data = []
        if target.get("resource") == "Fixtures":
            data = native.glob([root + "Fixtures/**"])
            srcs.append("Tools/BuildStudy/FixtureBundle.swift")
        if name == "TetherRemoteTests":
            data.append(":browser_bundle")
        if name == "TetherPhysicalTests":
            data.append("Packages/TetherPhysical/Driver/TetherDriver.xcodeproj/project.pbxproj")
        if name == "TetherThemeTests":
            data.append("//Packages/TetherRemote:Web/src/lib/themes.generated.ts")
        if name == "TetherDaemonTests":
            data.append(":tether-daemon")
        if name in _SERIAL:
            srcs.append("Tools/BuildStudy/SerialTestMain.swift")
        swift_test(
            name = name,
            module_name = name,
            srcs = srcs,
            copts = opts,
            deps = deps,
            data = data,
            env = {"PACKAGE_RESOURCE_BUNDLE_PATH": "."} if name == "TetherRemoteTests" else {},
            discover_tests = name not in _SERIAL,
            linkopts = linkopts + _TEST_RPATHS,
        )
    elif kind == "executable":
        swift_binary(
            name = target["product"],
            module_name = target["product"].replace("-", "_"),
            srcs = srcs,
            copts = opts,
            deps = deps,
            linkopts = linkopts,
        )
        if name == "TetherRecordingInspect":
            # The unit tests import the command without its @main entry point.
            swift_library(
                name = name,
                module_name = name,
                srcs = [root + "RecordingInspectCommand.swift"],
                copts = opts,
                deps = deps,
            )
    else:
        swift_library(
            name = name,
            module_name = name,
            srcs = srcs,
            copts = opts,
            deps = deps,
            data = [":browser_bundle"] if target.get("resource") == "Web" else [],
            linkopts = linkopts,
        )

def swift_targets():
    products = []
    tests = []
    for package, targets in PACKAGES.items():
        for target in targets:
            _declare(package, target)
            if target["kind"] == "test":
                tests.append(":" + target["name"])
            else:
                products.append(":" + target.get("product", target["name"]))
    native.filegroup(name = "workspace", srcs = products + [":rust_native", ":rust_wasm", ":browser_bundle"])
    native.test_suite(name = "package_tests", tests = tests)
    swift_test(
        name = "RustSmokeTests",
        srcs = ["Tools/BuildStudy/RemoteKitTests.swift"],
        copts = ["-swift-version", "6", "-warnings-as-errors"],
        linkopts = _TEST_RPATHS,
        deps = [":TetherRemoteFFI", ":TetherRemoteKit"],
    )
