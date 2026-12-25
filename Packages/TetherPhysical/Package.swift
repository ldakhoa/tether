// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherPhysical",
    // TetherCore requires macOS 26, so this package does too.
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherPhysical", targets: ["TetherPhysical"]),
        .executable(name: "tether-physical", targets: ["tether-physical"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
    ],
    targets: [
        // Live input over the device's own HID service (dtuhidd), reached through the CoreDevice
        // tunnel with RemoteXPC.framework, which it loads with dlopen. See the header.
        .target(
            name: "TetherPhysicalBridge",
            linkerSettings: [
                .linkedFramework("Foundation"),
            ]
        ),
        // Talks to physical devices through `xcrun devicectl`, `xcodebuild`, `log`,
        // AVFoundation/CoreMediaIO screen capture, IOKit USB notifications, Network.framework
        // (to reach the driver, an XCUITest runner Tether builds and signs itself; see Driver/)
        // and, for live touch and buttons, the device's HID service (TetherPhysicalBridge).
        .target(
            name: "TetherPhysical",
            dependencies: [
                "TetherPhysicalBridge",
                .product(name: "TetherCore", package: "TetherCore"),
            ],
            linkerSettings: [
                .linkedFramework("AVFoundation"),
                .linkedFramework("CoreMediaIO"),
                .linkedFramework("CoreMedia"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("IOKit"),
                .linkedFramework("IOSurface"),
                .linkedFramework("Network"),
            ]
        ),
        .executableTarget(
            name: "tether-physical",
            dependencies: [
                "TetherPhysical",
                .product(name: "TetherCore", package: "TetherCore"),
            ]
        ),
        .testTarget(
            name: "TetherPhysicalTests",
            dependencies: [
                "TetherPhysical",
                "TetherPhysicalBridge",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ],
            resources: [.copy("Fixtures")]
        ),
    ],
    swiftLanguageModes: [.v6]
)
