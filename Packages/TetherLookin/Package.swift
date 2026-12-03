// swift-tools-version: 6.2
import PackageDescription

// Talks to LookinServer (an iOS framework apps embed in Debug builds) to read and change the
// live view hierarchy. The wire format is implemented here from the protocol's behaviour; no
// LookinServer or Lookin source is included. `Fixture/` holds an iOS app for the live check.
let package = Package(
    name: "TetherLookin",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherLookin", targets: ["TetherLookin"]),
        .library(name: "TetherLookinTesting", targets: ["TetherLookinTesting"]),
    ],
    targets: [
        .target(name: "TetherLookin"),
        // A scripted `LookinService` for tests of code that uses one.
        .target(name: "TetherLookinTesting", dependencies: ["TetherLookin"]),
        .testTarget(name: "TetherLookinTests", dependencies: ["TetherLookin", "TetherLookinTesting"]),
    ],
    swiftLanguageModes: [.v6]
)
