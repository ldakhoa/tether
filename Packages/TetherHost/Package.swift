// swift-tools-version: 6.2
import PackageDescription

let packages = [
    "TetherAgent", "TetherAndroid", "TetherCore", "TetherLookin", "TetherPhysical", "TetherPrompts",
    "TetherRecording", "TetherWebInspector",
]

let package = Package(
    name: "TetherHost",
    platforms: [.macOS(.v26)],
    products: [.library(name: "TetherHost", targets: ["TetherHost"])],
    dependencies: packages.map { .package(path: "../\($0)") } + [
        .package(path: "../TetherNetworkFilter"), .package(path: "../TetherRemote"),
    ],
    targets: [
        .target(
            name: "TetherHost",
            dependencies: packages.map { .product(name: $0, package: $0) }
                + [
                    .product(name: "SimulatorOwner", package: "TetherNetworkFilter"),
                    .product(name: "TetherRemoteHost", package: "TetherRemote"),
                    .product(name: "TetherHubLink", package: "TetherAgent"),
                ]
        ),
        .testTarget(
            name: "TetherHostTests",
            dependencies: [
                "TetherHost",
                .product(name: "TetherAgent", package: "TetherAgent"),
                .product(name: "TetherAgentTesting", package: "TetherAgent"),
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
                .product(name: "TetherHubLink", package: "TetherAgent"),
                .product(name: "TetherPrompts", package: "TetherPrompts"),
                .product(name: "TetherRemoteHost", package: "TetherRemote"),
            ]
        ),
    ],
    swiftLanguageModes: [.v6]
)
