// swift-tools-version: 6.2
import PackageDescription

// Talks to a booted simulator's web inspector service (webinspectord_sim) to list Safari tabs and
// inspectable web views, and to run WebKit Inspector protocol commands on one of them. The wire
// format is implemented here from observed behaviour and the protocol's public description; see
// PROTOCOL.md.
let package = Package(
    name: "TetherWebInspector",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherWebInspector", targets: ["TetherWebInspector"]),
        .library(name: "TetherWebInspectorTesting", targets: ["TetherWebInspectorTesting"]),
    ],
    targets: [
        .target(name: "TetherWebInspector"),
        // A scripted `WebInspectorService` for tests of code that uses one.
        .target(name: "TetherWebInspectorTesting", dependencies: ["TetherWebInspector"]),
        .testTarget(
            name: "TetherWebInspectorTests",
            dependencies: ["TetherWebInspector", "TetherWebInspectorTesting"],
            resources: [.copy("Fixtures")]
        ),
    ],
    swiftLanguageModes: [.v6]
)
