// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherCore",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherCore", targets: ["TetherCore"]),
        .library(name: "TetherCoreTesting", targets: ["TetherCoreTesting"]),
        .library(name: "TetherPresentation", targets: ["TetherPresentation"]),
    ],
    targets: [
        .target(name: "TetherCore"),
        .target(name: "TetherCoreTesting", dependencies: ["TetherCore"]),
        .target(name: "TetherPresentation", dependencies: ["TetherCore"]),
        .testTarget(name: "TetherCoreTests", dependencies: ["TetherCore", "TetherCoreTesting"]),
        .testTarget(name: "TetherPresentationTests", dependencies: ["TetherPresentation", "TetherCore", "TetherCoreTesting"]),
    ],
    swiftLanguageModes: [.v6]
)
