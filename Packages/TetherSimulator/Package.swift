// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherSimulator",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherSimulator", targets: ["TetherSimulator"]),
        .executable(name: "tether-sim", targets: ["tether-sim"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
        .package(path: "../TetherViewProbe"),
    ],
    targets: [
        // Every call into CoreSimulator, SimulatorKit and AccessibilityPlatformTranslation lives here.
        // The frameworks are loaded with dlopen at runtime, so nothing private is linked.
        .target(
            name: "TetherSimulatorBridge",
            linkerSettings: [
                .linkedLibrary("archive"),
                .linkedFramework("Foundation"),
                .linkedFramework("AppKit"),
                .linkedFramework("IOSurface"),
                // IOCFSerialize, for the hinge report a foldable's HID service reads.
                .linkedFramework("IOKit"),
            ]
        ),
        // The frame file shared with the camera library injected into simulator apps
        // (SimCamera/). Plain C, so the library compiles the same code for the simulator.
        .target(name: "TetherCameraFeed"),
        .target(
            name: "TetherSimulator",
            dependencies: [
                "TetherSimulatorBridge",
                "TetherCameraFeed",
                .product(name: "TetherViewProbe", package: "TetherViewProbe"),
                .product(name: "TetherCore", package: "TetherCore"),
            ]
        ),
        .executableTarget(
            name: "tether-sim",
            dependencies: [
                "TetherSimulator",
                .product(name: "TetherCore", package: "TetherCore"),
            ]
        ),
        .testTarget(
            name: "TetherSimulatorTests",
            dependencies: [
                "TetherSimulator",
                "TetherSimulatorBridge",
                "TetherCameraFeed",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
