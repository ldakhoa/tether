// swift-tools-version: 6.2
import PackageDescription

// The 3D view inspector window: an app's view hierarchy taken apart layer by layer, to turn,
// spread and click through, with an outline of the views and the selected view's properties.
// Snapshots come from a `ViewSnapshotSource`: `ProbeSnapshotSource` reads apps Tether launched with
// its view probe, `LookinSnapshotSource` apps that embed LookinServer, `ElementSnapshotSource` a
// screen's accessibility elements, and `ViewSnapshot.demo` is a made-up screen for demo mode and
// tests.
let package = Package(
    name: "TetherViewInspector",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherViewInspector", targets: ["TetherViewInspector"]),
    ],
    dependencies: [
        .package(path: "../TetherLookin"),
        .package(path: "../TetherViewProbe"),
    ],
    targets: [
        .target(
            name: "TetherViewInspector",
            dependencies: [
                .product(name: "TetherLookin", package: "TetherLookin"),
                .product(name: "TetherViewProbe", package: "TetherViewProbe"),
            ]
        ),
        .testTarget(
            name: "TetherViewInspectorTests",
            dependencies: [
                "TetherViewInspector",
                .product(name: "TetherLookin", package: "TetherLookin"),
                .product(name: "TetherLookinTesting", package: "TetherLookin"),
                .product(name: "TetherViewProbe", package: "TetherViewProbe"),
                .product(name: "TetherViewProbeTesting", package: "TetherViewProbe"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
