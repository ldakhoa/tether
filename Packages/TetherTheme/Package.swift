// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "TetherTheme",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherTheme", targets: ["TetherTheme"]),
        .executable(name: "tether-theme-demo", targets: ["tether-theme-demo"]),
    ],
    targets: [
        .target(name: "TetherTheme"),
        .executableTarget(name: "tether-theme-demo", dependencies: ["TetherTheme"]),
        .testTarget(name: "TetherThemeTests", dependencies: ["TetherTheme"]),
    ],
    swiftLanguageModes: [.v6]
)
