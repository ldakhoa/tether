// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherNetworkFilter",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherNetworkFilter", targets: ["TetherNetworkFilter"]),
        .executable(name: "TetherFilterService", targets: ["TetherFilterService"]),
        .executable(name: "TetherNetwork", targets: ["TetherNetwork"]),
    ],
    targets: [
        .target(name: "TetherNetworkFilter"),
        .target(name: "FilterEngine", dependencies: ["TetherNetworkFilter"], linkerSettings: [.linkedLibrary("bsm")]),
        .executableTarget(name: "TetherFilterService", dependencies: ["FilterEngine", "TetherNetworkFilter"]),
        .executableTarget(name: "TetherNetwork", dependencies: ["TetherNetworkFilter"]),
        .testTarget(name: "TetherNetworkFilterTests", dependencies: ["FilterEngine", "TetherNetworkFilter"]),
    ]
)
