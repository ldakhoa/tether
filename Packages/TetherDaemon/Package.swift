// swift-tools-version: 6.2
import PackageDescription

let packages = [
    "TetherCore", "TetherSimulator", "TetherAndroid", "TetherAgent", "TetherRecording",
    "TetherHost", "TetherPhysical",
]
let warnings: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
    name: "TetherDaemon",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherDaemonCore", targets: ["TetherDaemonCore"]),
        .executable(name: "tether-daemon", targets: ["tether-daemon"]),
    ],
    dependencies: packages.map { .package(path: "../\($0)") } + [.package(path: "../TetherRemote")],
    targets: [
        .target(name: "FleetFileOperations"),
        .target(
            name: "TetherDaemonCore",
            dependencies: packages.map { .product(name: $0, package: $0) }
                + [
                    "FleetFileOperations",
                    .product(name: "TetherCoreTesting", package: "TetherCore"),
                    .product(name: "TetherRemoteHost", package: "TetherRemote"),
                    .product(name: "TetherHubLink", package: "TetherAgent"),
                ],
            swiftSettings: warnings
        ),
        .executableTarget(name: "tether-daemon", dependencies: ["TetherDaemonCore"], swiftSettings: warnings),
        .testTarget(
            name: "TetherDaemonTests",
            dependencies: [
                "TetherDaemonCore", "tether-daemon", .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
                .product(name: "TetherHost", package: "TetherHost"),
                .product(name: "TetherRecording", package: "TetherRecording"),
                .product(name: "TetherSimulator", package: "TetherSimulator"),
                // Pairs with a running daemon as a browser does.
                .product(name: "TetherRemoteClient", package: "TetherRemote"),
                .product(name: "TetherRemoteHost", package: "TetherRemote"),
                .product(name: "TetherAgent", package: "TetherAgent"),
                .product(name: "TetherPhysical", package: "TetherPhysical"),
            ],
            swiftSettings: warnings
        ),
    ],
    swiftLanguageModes: [.v6]
)
