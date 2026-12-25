// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherAndroid",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherAndroid", targets: ["TetherAndroid"]),
        .executable(name: "tether-android", targets: ["tether-android"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
    ],
    targets: [
        // Talks to the emulator over its own wire protocols (adb, the console, gRPC), so it needs
        // no adb or Java on this Mac: only the SDK's `emulator` binary to start AVDs.
        .target(
            name: "TetherAndroid",
            dependencies: [
                .product(name: "TetherCore", package: "TetherCore"),
            ],
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("IOSurface"),
                .linkedFramework("Accelerate"),
                .linkedFramework("CoreMedia"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("VideoToolbox"),
            ]
        ),
        .executableTarget(
            name: "tether-android",
            dependencies: [
                "TetherAndroid",
                .product(name: "TetherCore", package: "TetherCore"),
            ]
        ),
        .testTarget(
            name: "TetherAndroidTests",
            dependencies: [
                "TetherAndroid",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ],
            resources: [.copy("Fixtures")]
        ),
    ],
    swiftLanguageModes: [.v6]
)
