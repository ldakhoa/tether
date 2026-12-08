// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherRecording",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherRecording", targets: ["TetherRecording"]),
        .executable(name: "tether-recording-inspect", targets: ["TetherRecordingInspect"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
    ],
    targets: [
        .target(
            name: "TetherRecording",
            dependencies: [
                .product(name: "TetherCore", package: "TetherCore"),
            ]
        ),
        .executableTarget(name: "TetherRecordingInspect", dependencies: ["TetherRecording"]),
        .testTarget(
            name: "TetherRecordingTests",
            dependencies: [
                "TetherRecording",
                "TetherRecordingInspect",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
