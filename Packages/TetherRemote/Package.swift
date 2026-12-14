// swift-tools-version: 6.2
import PackageDescription

// Run Scripts/build-remote-core.sh first: it builds the Rust protocol (Core/crates/tether-remote)
// into Frameworks/ and generates Sources/TetherRemoteFFI/TetherRemoteFFI.swift. Both are build
// products and not checked in.
let strict: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
    name: "TetherRemote",
    platforms: [.macOS(.v26), .iOS(.v26)],
    products: [
        /// The Mac side: serves the devices of a `DeviceRegistry` to paired iPhones and iPads.
        .library(name: "TetherRemoteHost", targets: ["TetherRemoteHost"]),
        /// The iPhone and iPad side (also builds for macOS, for tests and tools).
        .library(name: "TetherRemoteClient", targets: ["TetherRemoteClient"]),
        .executable(name: "tether-remote-host", targets: ["tether-remote-host"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
        .package(path: "../TetherNetworkFilter"),
        .package(path: "../TetherSimulator"),
    ],
    targets: [
        // libtether_remote_ffi.a (Core/crates/tether-remote-ffi) for macOS, iOS and the iOS
        // Simulator, and its C header.
        .binaryTarget(name: "TetherRemoteRust", path: "Frameworks/TetherRemoteRust.xcframework"),
        // The generated UniFFI bindings. Not held to warnings-as-errors: the file is generated.
        .target(name: "TetherRemoteFFI", dependencies: ["TetherRemoteRust"]),
        // Transport, Keychain and clock code both sides share.
        .target(name: "TetherRemoteKit", dependencies: ["TetherRemoteFFI"], swiftSettings: strict),
        .target(
            name: "TetherRemoteHost",
            dependencies: [
                "TetherRemoteKit",
                "TetherRemoteFFI",
                .product(name: "TetherNetworkFilter", package: "TetherNetworkFilter", condition: .when(platforms: [.macOS])),
                .product(name: "TetherCore", package: "TetherCore", condition: .when(platforms: [.macOS])),
            ],
            // The web client the Mac serves to a browser on the same Mac (see BrowserAccess.swift).
            resources: [.copy("Web")],
            swiftSettings: strict
        ),
        .target(name: "TetherRemoteClient", dependencies: ["TetherRemoteKit", "TetherRemoteFFI"], swiftSettings: strict),
        // A host for trying the iOS app without the Mac app: `--demo` serves fake devices,
        // otherwise the Mac's simulators.
        .executableTarget(
            name: "tether-remote-host",
            dependencies: [
                "TetherRemoteHost",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
                .product(name: "TetherSimulator", package: "TetherSimulator"),
            ],
            swiftSettings: strict
        ),
        .testTarget(
            name: "TetherRemoteTests",
            dependencies: [
                "TetherRemoteHost",
                "TetherRemoteClient",
                .product(name: "TetherNetworkFilter", package: "TetherNetworkFilter"),
                "TetherRemoteKit",
                .product(name: "TetherCore", package: "TetherCore"),
                .product(name: "TetherCoreTesting", package: "TetherCore"),
            ],
            swiftSettings: strict
        ),
    ],
    swiftLanguageModes: [.v6]
)
