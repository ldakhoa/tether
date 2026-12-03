// swift-tools-version: 6.2
import PackageDescription

// Talks to a booted simulator's web inspector service (webinspectord_sim) to list Safari tabs and
// inspectable web views, and to run WebKit Inspector protocol commands on one of them. The wire
// format is implemented here from observed behaviour and the protocol's public description; see
// PROTOCOL.md.
let package = Package(
    name: "TetherWebInspector",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherWebInspector", targets: ["TetherWebInspector"]),
    ],
    targets: [
        .target(name: "TetherWebInspector"),
    ],
    swiftLanguageModes: [.v6]
)
