// swift-tools-version: 6.2
import PackageDescription

// Recognises system prompts and app alerts in a device's accessibility tree (permission
// requests, Face ID, passcode, Apple Account, purchases, "Open in", app alerts and action
// sheets), watches a `DeviceSession` for them, and answers them by tapping a button. Recognition
// relies on the shape of the tree first and on English text second (`PromptVocabulary`).
// `Fixture/` holds an iOS app that raises each prompt, for the live check.
let package = Package(
    name: "TetherPrompts",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "TetherPrompts", targets: ["TetherPrompts"]),
        .library(name: "TetherPromptsTesting", targets: ["TetherPromptsTesting"]),
        .executable(name: "tether-prompts", targets: ["tether-prompts"]),
    ],
    dependencies: [
        .package(path: "../TetherCore"),
    ],
    targets: [
        .target(name: "TetherPrompts", dependencies: ["TetherCore"]),
        // A scripted `DeviceSession` whose screen changes when a button is tapped.
        .target(name: "TetherPromptsTesting", dependencies: ["TetherPrompts", "TetherCore"]),
        // Reads a tree as JSON (as `tether-sim ui --json` prints it) and says what it recognises.
        .executableTarget(name: "tether-prompts", dependencies: ["TetherPrompts", "TetherCore"]),
        .testTarget(
            name: "TetherPromptsTests",
            dependencies: ["TetherPrompts", "TetherPromptsTesting", "TetherCore"],
            resources: [.copy("Fixtures")]
        ),
    ],
    swiftLanguageModes: [.v6]
)
