// swift-tools-version: 6.2
import PackageDescription

// Reads the live view hierarchy of apps on an iOS simulator through Tether's own view probe: a
// small library (`Probe/`, built by Scripts/build-view-probe.sh) that Tether inserts into an app
// when it launches it, so the app needs no SDK. `PROTOCOL.md` describes the probe's socket
// protocol; `Fixture/` holds an iOS app and the live check.
let package = Package(
    name: "TetherViewProbe",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherViewProbe", targets: ["TetherViewProbe"]),
        .library(name: "TetherViewProbeTesting", targets: ["TetherViewProbeTesting"]),
        .executable(name: "tether-viewprobe", targets: ["tether-viewprobe"]),
    ],
    targets: [
        .target(name: "TetherViewProbe"),
        // A scripted `ViewProbeService` for tests of code that uses one.
        .target(name: "TetherViewProbeTesting", dependencies: ["TetherViewProbe"]),
        // Prints what the probe in a running app serves; used by Fixture/live-check.sh.
        .executableTarget(name: "tether-viewprobe", dependencies: ["TetherViewProbe"]),
        .testTarget(name: "TetherViewProbeTests", dependencies: ["TetherViewProbe", "TetherViewProbeTesting"]),
    ],
    swiftLanguageModes: [.v6]
)
