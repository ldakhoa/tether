// swift-tools-version: 6.2
import PackageDescription

// Talks to a booted simulator's web inspector service (webinspectord_sim) to list Safari tabs and
// inspectable web views, and to run WebKit Inspector protocol commands on one of them. The wire
// format is implemented here from observed behaviour and the protocol's public description; see
// PROTOCOL.md. `Fixture/` holds an iOS app with a web view for the live check.
let package = Package(
    name: "TetherWebInspector",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherWebInspector", targets: ["TetherWebInspector"]),
        .library(name: "TetherWebInspectorTesting", targets: ["TetherWebInspectorTesting"]),
        .library(name: "TetherWebInspectorWindows", targets: ["TetherWebInspectorWindows"]),
        .executable(name: "tether-webinspector", targets: ["tether-webinspector"]),
    ],
    targets: [
        .target(name: "TetherWebInspector"),
        // A scripted `WebInspectorService` for tests of code that uses one.
        .target(name: "TetherWebInspectorTesting", dependencies: ["TetherWebInspector"]),
        // Safari's Web Inspector front end (the system's own files, read at run time) in a window
        // of Tether's own, and the Web Views window that lists what can be inspected.
        .target(name: "TetherWebInspectorWindows", dependencies: ["TetherWebInspector"]),
        // Drives the live service from a terminal, for live checks.
        .executableTarget(name: "tether-webinspector", dependencies: ["TetherWebInspector", "TetherWebInspectorWindows"]),
        .testTarget(
            name: "TetherWebInspectorTests",
            dependencies: ["TetherWebInspector", "TetherWebInspectorTesting"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "TetherWebInspectorWindowsTests",
            dependencies: ["TetherWebInspectorWindows", "TetherWebInspector", "TetherWebInspectorTesting"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
