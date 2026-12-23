// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "MirrorBench",
    platforms: [.macOS(.v26)],
    dependencies: [.package(path: "../../Packages/TetherCore")],
    targets: [
        .executableTarget(name: "MirrorBench", dependencies: [
            .product(name: "TetherCore", package: "TetherCore"),
            .product(name: "TetherPresentation", package: "TetherCore"),
        ]),
        .testTarget(name: "MirrorBenchTests", dependencies: ["MirrorBench"]),
    ],
    swiftLanguageModes: [.v6]
)
