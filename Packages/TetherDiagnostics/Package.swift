// swift-tools-version: 6.2
import PackageDescription

// Collects what helps find a problem with Tether (the Mac and its developer tools, simulators,
// emulators and iPhones, Tether's settings, logs and crash reports) into one zip the person can
// attach to a bug report. Everything passes one scrubber that removes who the person is, and
// nothing leaves the Mac. The library is what the app's Help › Export Diagnostics… uses; the
// command does the same for an agent. Depends on no other Tether package.
let package = Package(
    name: "TetherDiagnostics",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherDiagnostics", targets: ["TetherDiagnostics"]),
        .library(name: "TetherDiagnosticsTesting", targets: ["TetherDiagnosticsTesting"]),
        .executable(name: "tether-diagnostics", targets: ["tether-diagnostics"]),
    ],
    targets: [
        .target(name: "TetherDiagnostics"),
        // A scripted `CommandRunner` for tests of code that collects diagnostics.
        .target(name: "TetherDiagnosticsTesting", dependencies: ["TetherDiagnostics"]),
        // Exports the same file from a terminal.
        .executableTarget(name: "tether-diagnostics", dependencies: ["TetherDiagnostics"]),
        .testTarget(
            name: "TetherDiagnosticsTests",
            dependencies: ["TetherDiagnostics", "TetherDiagnosticsTesting"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
