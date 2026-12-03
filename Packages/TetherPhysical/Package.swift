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
        // Talks to physical devices only through Apple's supported tools and frameworks:
        // `xcrun devicectl`, `xcodebuild`, `log`, AVFoundation/CoreMediaIO screen capture,
        // IOKit USB notifications and Network.framework (to reach the driver, an XCUITest
        // runner Tether builds and signs itself; see Driver/).
        .target(
            name: "TetherPhysical",
            dependencies: [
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
                .product(name: "TetherCore", package: "TetherCore"),
            ],
            resources: [.copy("Fixtures")]
        ),
    ],
    swiftLanguageModes: [.v6]
)
