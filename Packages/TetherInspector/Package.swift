// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherInspector",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherInspector", targets: ["TetherInspector"]),
        .library(name: "TetherInspectorTesting", targets: ["TetherInspectorTesting"]),
        .executable(name: "tether-inspector-demo", targets: ["tether-inspector-demo"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
        .package(path: "../TetherNetworkMetrics"),
        .package(path: "../TetherTheme"),
    ],
    targets: [
        .target(
            name: "TetherInspector",
            dependencies: [
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherNetworkMetrics", package: "TetherNetworkMetrics"),
                .product(name: "TetherTheme", package: "TetherTheme"),
            ]
        ),
        .target(
            name: "TetherInspectorTesting",
            dependencies: [
                "TetherInspector",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
        .executableTarget(
            name: "tether-inspector-demo",
            dependencies: [
                "TetherInspector",
                "TetherInspectorTesting",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
        .testTarget(
            name: "TetherInspectorTests",
            dependencies: [
                "TetherInspector",
                .product(name: "TetherTheme", package: "TetherTheme"),
                "TetherInspectorTesting",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
