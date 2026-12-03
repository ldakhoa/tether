// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherCore",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherCore", targets: ["TetherCore"]),
        .library(name: "TetherCoreTesting", targets: ["TetherCoreTesting"]),
    ],
    targets: [
        .target(name: "TetherCore"),
        .target(name: "TetherCoreTesting", dependencies: ["TetherCore"]),
        .testTarget(name: "TetherCoreTests", dependencies: ["TetherCore", "TetherCoreTesting"]),
    ],
    swiftLanguageModes: [.v6]
)
