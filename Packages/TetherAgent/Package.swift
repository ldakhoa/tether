// swift-tools-version: 6.2
import PackageDescription

// Run Scripts/build-core.sh first: it builds the Rust core into Frameworks/ and generates
// Sources/TetherCoreFFI/TetherCoreFFI.swift. Both are build products and not checked in.
let package = Package(
    name: "TetherAgent",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherAgent", targets: ["TetherAgent"]),
        .library(name: "TetherAgentTesting", targets: ["TetherAgentTesting"]),
        .library(name: "TetherHubLink", targets: ["TetherHubLink"]),
        .executable(name: "tether-agent-demo", targets: ["tether-agent-demo"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
        .package(path: "../TetherLookin"),
        .package(path: "../TetherPrompts"),
        .package(path: "../TetherWebInspector"),
        // TetherHubLink joins its remote control server to a fleet hub.
        .package(path: "../TetherRemote"),
        .package(path: "../TetherRecording"),
        // Only the opt-in live tests use it: a real simulator's session.
        .package(path: "../TetherSimulator"),
        // Only the opt-in live tests use it too: a real Android emulator's session.
        .package(path: "../TetherAndroid"),
    ],
    targets: [
        // libtether_ffi.a (Core/crates/tether-ffi) and its C header.
        .binaryTarget(name: "TetherCoreRust", path: "Frameworks/TetherCoreRust.xcframework"),
        // The generated UniFFI bindings. Only TetherAgent and TetherHubLink import them, and only
        // internally; TetherAgent's tests do too, to call its adapters as the core does.
        .target(
            name: "TetherCoreFFI",
            dependencies: ["TetherCoreRust"],
            linkerSettings: [
                // What the Rust standard library and its dependencies link against
                // (`rustc --print native-static-libs`).
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("iconv"),
            ]
        ),
        .target(
            name: "TetherAgent",
            dependencies: [
                "TetherCoreFFI",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherLookin", package: "TetherLookin"),
                .product(name: "TetherPrompts", package: "TetherPrompts"),
                .product(name: "TetherWebInspector", package: "TetherWebInspector"),
            ]
        ),
        // A Mac's link to a fleet hub (Core/crates/tether-hub-link), over a RemoteControlServer.
        // Apart from TetherAgent so that only what joins a hub links TetherRemote with it.
        .target(
            name: "TetherHubLink",
            dependencies: [
                "TetherAgent",
                "TetherCoreFFI",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherRemoteHost", package: "TetherRemote"),
                .product(name: "TetherRecording", package: "TetherRecording"),
            ]
        ),
        // Scripted approvals, handoff and recording, for tests and the demo.
        .target(
            name: "TetherAgentTesting",
            dependencies: [.product(name: "TetherCore", package: "TetherCore")]
        ),
        // Serves the fake devices of TetherCoreTesting on a socket, for trying agents and the
        // helper without the app.
        .executableTarget(
            name: "tether-agent-demo",
            dependencies: [
                "TetherAgent",
                "TetherAgentTesting",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
        .testTarget(
            name: "TetherAgentTests",
            dependencies: [
                "TetherAgent",
                "TetherCoreFFI",
                "TetherAgentTesting",
                "TetherHubLink",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
                .product(name: "TetherRemoteHost", package: "TetherRemote"),
                .product(name: "TetherLookin", package: "TetherLookin"),
                .product(name: "TetherLookinTesting", package: "TetherLookin"),
                .product(name: "TetherPrompts", package: "TetherPrompts"),
                .product(name: "TetherPromptsTesting", package: "TetherPrompts"),
                .product(name: "TetherWebInspector", package: "TetherWebInspector"),
                .product(name: "TetherWebInspectorTesting", package: "TetherWebInspector"),
                .product(name: "TetherSimulator", package: "TetherSimulator"),
                .product(name: "TetherAndroid", package: "TetherAndroid"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
