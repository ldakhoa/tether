// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "TetherNetworkMetrics",
    platforms: [.iOS(.v15), .macOS(.v12)],
    products: [.library(name: "TetherNetworkMetrics", targets: ["TetherNetworkMetrics"])],
    targets: [
        .target(name: "TetherNetworkMetrics"),
        .testTarget(name: "TetherNetworkMetricsTests", dependencies: ["TetherNetworkMetrics"]),
    ]
)
