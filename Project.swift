import ProjectDescription

let deploymentTarget: DeploymentTargets = .macOS("26.0")

/// The GitHub repository the app's public pages come from: the update feed and Help ▸ Report a
/// Bug…. A fork changes this one line.
let repositoryURL = "https://github.com/ldakhoa/tether"

/// The release app's bundle identifier. A Debug build is `dev.tether.Tether.debug`, named
/// "Tether Debug": its own preferences, folders, socket, Keychain items and quit request, so it
/// can run beside the release app without touching it (`TetherIdentity` in TetherCore and
/// `tether_core::identity` derive every name from the running bundle).
let releaseBundleID = "dev.tether.Tether"
let nightlyBundleID = releaseBundleID + ".nightly"
let debugBundleID = releaseBundleID + ".debug"

let project = Project(
    name: "Tether",
    options: .options(
        automaticSchemesOptions: .disabled,
        disableBundleAccessors: true,
        disableSynthesizedResourceAccessors: true
    ),
    packages: [
        .package(path: "Packages/TetherAgent"),
        // Android emulators: talks to them over adb, the console and gRPC (no adb or Java needed).
        .package(path: "Packages/TetherAndroid"),
        .package(path: "Packages/TetherCore"),
        // Help ▸ Export Diagnostics…
        .package(path: "Packages/TetherDiagnostics"),
        .package(path: "Packages/TetherHost"),
        .package(path: "Packages/TetherInspector"),
        .package(path: "Packages/TetherLookin"),
        .package(path: "Packages/TetherPhysical"),
        // Recognises permission prompts and alerts, for the get_alert and handle_alert tools.
        .package(path: "Packages/TetherPrompts"),
        .package(path: "Packages/TetherRecording"),
        // Remote control from the iPhone and iPad app. Its Rust library comes from
        // Scripts/build-remote-core.sh, which a clean checkout runs once before `tuist generate`.
        .package(path: "Packages/TetherRemote"),
        .package(path: "Packages/TetherSimulator"),
        .package(path: "Packages/TetherTheme"),
        // Inspect Views…: an app's view hierarchy in 3D.
        .package(path: "Packages/TetherViewInspector"),
        // Reads the views of a simulator app Tether relaunches for the View Inspector. Its library
        // comes from Scripts/build-view-probe.sh (the phases below).
        .package(path: "Packages/TetherViewProbe"),
        // Lists and reads simulator web views, for the web view tools.
        .package(path: "Packages/TetherWebInspector"),
        // App updates: Check for Updates… and Settings ▸ General ▸ Updates. Pinned to one release;
        // Scripts/release-mac.sh uses the sign_update tool from the same package.
        .remote(url: "https://github.com/sparkle-project/Sparkle", requirement: .exact("2.10.1")),
    ],
    settings: .settings(
        base: [
            "SWIFT_VERSION": "6.0",
            "SWIFT_STRICT_CONCURRENCY": "complete",
            "MACOSX_DEPLOYMENT_TARGET": "26.0",
            // Ad hoc signing so the app runs locally without a team.
            "CODE_SIGN_IDENTITY": "-",
            "CODE_SIGN_STYLE": "Manual",
            "DEVELOPMENT_TEAM": "",
        ],
        configurations: [
            .debug(name: .debug),
            .release(name: .release),
            .release(name: "Nightly"),
        ]
    ),
    targets: [
        .target(
            name: "Tether",
            destinations: .macOS,
            product: .app,
            bundleId: releaseBundleID,
            deploymentTargets: deploymentTarget,
            infoPlist: .extendingDefault(with: [
                "CFBundleDisplayName": "$(TETHER_DISPLAY_NAME)",
                "CFBundleShortVersionString": "$(MARKETING_VERSION)",
                "CFBundleVersion": "$(CURRENT_PROJECT_VERSION)",
                "LSApplicationCategoryType": "public.app-category.developer-tools",
                // A connected device's screen arrives as an external capture device, which macOS
                // files under camera access; without this text macOS ends the app when it asks.
                // The simulator camera also asks, when the user picks one of this Mac's cameras.
                "NSCameraUsageDescription": "Tether shows the screen of an iPhone or iPad connected to this Mac, which macOS treats as camera access, and can show this Mac's camera to apps on a simulator when you choose it.",
                // A simulator's sound is captured with a Core Audio process tap while a paired
                // browser listens to it (Settings ▸ Remote ▸ Let Browsers Hear Devices, off by
                // default); macOS asks for System Audio Recording the first time and shows this.
                "NSAudioCaptureUsageDescription": "Tether sends a simulator's sound to the browser you paired while it listens, and keeps the simulator silent on this Mac meanwhile.",
                "NSHumanReadableCopyright": "",
                "NSPrincipalClass": "NSApplication",
                // Joining a fleet with a link asks the hub over HTTPS, or over http when the hub
                // runs on this Mac.
                "NSAppTransportSecurity": ["NSAllowsLocalNetworking": true],
                // The updater's feed and the key updates are signed with, from the build settings
                // below. Automatic checks start on, without asking first.
                "SUFeedURL": "$(TETHER_UPDATE_FEED_URL)",
                "SUPublicEDKey": "$(TETHER_UPDATE_PUBLIC_KEY)",
                // Help ▸ Report a Bug… opens this page. Empty: the menu item is not shown.
                "TetherNewIssueURL": "$(TETHER_NEW_ISSUE_URL)",
                // The About window links here ("Star on GitHub"). Empty: the link is not shown.
                "TetherRepositoryURL": "$(TETHER_REPOSITORY_URL)",
                "SUEnableAutomaticChecks": true,
            ]),
            sources: ["App/Sources/**"],
            resources: ["App/Resources/**", "App/DemoScreens/*.heic", "App/DemoScreens/*.json"],
            scripts: [
                // The Rust core: the static library TetherAgent links and the `tether-mcp` helper.
                // The script checks its own inputs (cargo and a stamp file) and is a no-op in about
                // a second when nothing changed, so it runs on every build: Xcode cannot see
                // changes inside `Core/crates`. A clean checkout must run it once before
                // `tuist generate`, because the package's XCFramework does not exist until then.
                // The XCFramework is not declared as an output: the package's binary target is
                // processed before this phase, and declaring it makes a dependency cycle. A Rust
                // change to the library therefore links on the build after the one that made it.
                .pre(
                    script: """
                    set -euo pipefail
                    if [[ "${CONFIGURATION}" == Debug ]]; then export TETHER_RUST_FAST=1; fi
                    "${SRCROOT}/Scripts/build-core.sh"
                    """,
                    name: "Build Rust core",
                    inputPaths: ["$(SRCROOT)/Core/Cargo.lock", "$(SRCROOT)/Core/crates"],
                    outputPaths: ["$(SRCROOT)/Core/build/tether-mcp", "$(SRCROOT)/Core/build/tether"],
                    basedOnDependencyAnalysis: false
                ),
                // Agents launch this helper by its path inside the bundle.
                .post(
                    script: """
                    set -euo pipefail
                    cp -f "${SRCROOT}/Core/build/tether-mcp" "${BUILT_PRODUCTS_DIR}/${EXECUTABLE_FOLDER_PATH}/tether-mcp"
                    """,
                    name: "Embed tether-mcp",
                    inputPaths: ["$(SRCROOT)/Core/build/tether-mcp"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(EXECUTABLE_FOLDER_PATH)/tether-mcp"]
                ),
                // The `tether` command-line tool. Settings ▸ Agents links ~/.local/bin/tether to
                // it. Signed here because Xcode signs only the app itself; the release script
                // signs it again with the Developer ID.
                .post(
                    script: """
                    set -euo pipefail
                    helpers="${BUILT_PRODUCTS_DIR}/${CONTENTS_FOLDER_PATH}/Helpers"
                    mkdir -p "$helpers"
                    cp -f "${SRCROOT}/Core/build/tether" "$helpers/tether"
                    codesign --force --identifier dev.tether.tether --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "$helpers/tether"
                    """,
                    name: "Embed tether command-line tool",
                    inputPaths: ["$(SRCROOT)/Core/build/tether"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(CONTENTS_FOLDER_PATH)/Helpers/tether"]
                ),
                .post(
                    script: """
                    set -euo pipefail
                    helper="${BUILT_PRODUCTS_DIR}/${CONTENTS_FOLDER_PATH}/Helpers/tether-panel-preview"
                    mkdir -p "$(dirname "$helper")"
                    if ! bash "${SRCROOT}/Tools/panel-preview/build.sh" "$helper"; then
                        rm -f "$helper"
                        echo "warning: CoreDevice preview unavailable; using devicectl"
                        exit 0
                    fi
                    codesign --force --identifier dev.tether.panel-preview --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "$helper"
                    """,
                    name: "Embed optional CoreDevice panel preview",
                    inputPaths: [
                        "$(SRCROOT)/Tools/panel-preview/build.sh", "$(SRCROOT)/Tools/panel-preview/Preview.swift",
                        "$(SRCROOT)/Tools/panel-preview/CoreDeviceClientSupport.swift",
                        "$(SRCROOT)/Tools/panel-preview/CoreDevice.swift", "$(SRCROOT)/Tools/panel-preview/CoreDeviceUtilities.swift",
                        "$(SRCROOT)/Packages/TetherPhysical/Sources/TetherPhysical/Display/DeviceStream/StreamLedger.swift"
                    ],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(CONTENTS_FOLDER_PATH)/Helpers/tether-panel-preview"]
                ),
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-recording-inspect.sh"
                    """,
                    name: "Build offline recording inspector",
                    outputPaths: ["$(SRCROOT)/Packages/TetherRecording/.build/release/tether-recording-inspect"],
                    basedOnDependencyAnalysis: false
                ),
                .post(
                    script: """
                    set -euo pipefail
                    helpers="${BUILT_PRODUCTS_DIR}/${CONTENTS_FOLDER_PATH}/Helpers"
                    mkdir -p "$helpers"
                    cp -f "${SRCROOT}/Packages/TetherRecording/.build/release/tether-recording-inspect" "$helpers/tether-recording-inspect"
                    codesign --force --identifier dev.tether.tether-recording-inspect --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "$helpers/tether-recording-inspect"
                    """,
                    name: "Embed offline recording inspector",
                    inputPaths: ["$(SRCROOT)/Packages/TetherRecording/.build/release/tether-recording-inspect"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(CONTENTS_FOLDER_PATH)/Helpers/tether-recording-inspect"]
                ),
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-duo-angle-watcher.sh"
                    """,
                    name: "Build Duo angle watcher",
                    inputPaths: [
                        "$(SRCROOT)/Scripts/build-duo-angle-watcher.sh",
                        "$(SRCROOT)/Packages/TetherSimulator/DuoAngleWatcher/TetherDuoAngleWatcher.m",
                    ],
                    outputPaths: ["$(SRCROOT)/Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher"]
                ),
                .post(
                    script: """
                    set -euo pipefail
                    cp -f "${SRCROOT}/Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher" \
                        "${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/TetherDuoAngleWatcher"
                    """,
                    name: "Embed Duo angle watcher",
                    inputPaths: ["$(SRCROOT)/Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/TetherDuoAngleWatcher"]
                ),
                // The agent skill that teaches agents the tools; Settings ▸ Agents installs it.
                .post(
                    script: """
                    set -euo pipefail
                    skill="${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/AgentSkill/tether"
                    rm -rf "$skill"
                    mkdir -p "$skill"
                    ditto "${SRCROOT}/Core/crates/tether-cli/skill/tether" "$skill"
                    """,
                    name: "Embed agent skill",
                    inputPaths: [
                        "$(SRCROOT)/Core/crates/tether-cli/skill/tether/SKILL.md",
                        "$(SRCROOT)/Core/crates/tether-cli/skill/tether/reference.md",
                    ],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/AgentSkill/tether/SKILL.md"]
                ),
                // The test runner's Xcode project, which Tether builds (from a copy in Application
                // Support) to control a real iPhone or iPad the person set up. Only the project and
                // its sources, laid out as in the package because the project reaches
                // `../Sources/TetherPhysical/Driver/DriverWire.swift`: no user data or build products.
                .post(
                    script: """
                    set -euo pipefail
                    package="${SRCROOT}/Packages/TetherPhysical"
                    driver="${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/DriverProject"
                    mkdir -p "$driver/Driver" "$driver/Sources/TetherPhysical/Driver"
                    rsync -a --delete --exclude xcuserdata --exclude build --exclude .DS_Store --exclude .gitignore \
                        "$package/Driver/" "$driver/Driver/"
                    cp -f "$package/Sources/TetherPhysical/Driver/DriverWire.swift" "$driver/Sources/TetherPhysical/Driver/DriverWire.swift"
                    """,
                    name: "Embed driver project",
                    inputPaths: [
                        "$(SRCROOT)/Packages/TetherPhysical/Driver/TetherDriver.xcodeproj/project.pbxproj",
                        "$(SRCROOT)/Packages/TetherPhysical/Driver/TetherDriverUITests/DriverServer.swift",
                        "$(SRCROOT)/Packages/TetherPhysical/Driver/TetherDriverUITests/DriverActions.swift",
                        "$(SRCROOT)/Packages/TetherPhysical/Driver/TetherDriverUITests/DriverTests.swift",
                        "$(SRCROOT)/Packages/TetherPhysical/Driver/TetherDriverUITests/TouchSynthesis.swift",
                        "$(SRCROOT)/Packages/TetherPhysical/Sources/TetherPhysical/Driver/DriverWire.swift",
                    ],
                    outputPaths: [
                        "$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/DriverProject/Driver/TetherDriver.xcodeproj/project.pbxproj",
                        "$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/DriverProject/Sources/TetherPhysical/Driver/DriverWire.swift",
                    ]
                ),
                // The simulator camera: a library for the iOS Simulator that Tether injects into
                // apps it launches with the camera on (Packages/TetherSimulator/SimCamera). The
                // script is a no-op when its sources have not changed.
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-sim-camera.sh"
                    """,
                    name: "Build simulator camera library",
                    inputPaths: [
                        "$(SRCROOT)/Packages/TetherSimulator/SimCamera/TetherSimCamera.m",
                        "$(SRCROOT)/Packages/TetherSimulator/Sources/TetherCameraFeed/TetherCameraFeed.c",
                        "$(SRCROOT)/Packages/TetherSimulator/Sources/TetherCameraFeed/include/TetherCameraFeed.h",
                        "$(SRCROOT)/Scripts/build-sim-camera.sh",
                    ],
                    outputPaths: ["$(SRCROOT)/Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib"]
                ),
                // `SimulatorCameraLibrary.locate` finds it in the app's Resources.
                .post(
                    script: """
                    set -euo pipefail
                    cp -f "${SRCROOT}/Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib" \
                        "${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/TetherSimCamera.dylib"
                    """,
                    name: "Embed simulator camera library",
                    inputPaths: ["$(SRCROOT)/Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/TetherSimCamera.dylib"]
                ),
                // The simulator sandbox: a library for the iOS Simulator that Tether loads into the
                // simulators a Fleet worker keeps in a sandbox (Packages/TetherSimulator/SimSandbox).
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-sim-sandbox.sh"
                    """,
                    name: "Build simulator sandbox library",
                    inputPaths: [
                        "$(SRCROOT)/Packages/TetherSimulator/SimSandbox/TetherSimSandbox.c",
                        "$(SRCROOT)/Scripts/build-sim-sandbox.sh",
                    ],
                    outputPaths: ["$(SRCROOT)/Packages/TetherSimulator/SimSandbox/build/TetherSimSandbox.dylib"]
                ),
                // `SimulatorSandboxLibrary.locate` finds it in the app's Resources.
                .post(
                    script: """
                    set -euo pipefail
                    cp -f "${SRCROOT}/Packages/TetherSimulator/SimSandbox/build/TetherSimSandbox.dylib" \
                        "${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/TetherSimSandbox.dylib"
                    """,
                    name: "Embed simulator sandbox library",
                    inputPaths: ["$(SRCROOT)/Packages/TetherSimulator/SimSandbox/build/TetherSimSandbox.dylib"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/TetherSimSandbox.dylib"]
                ),
                // The view probe: a library for the iOS Simulator that Tether inserts only into an
                // app the person relaunches from the View Inspector (Packages/TetherViewProbe). The
                // script is a no-op when its sources have not changed.
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-view-probe.sh"
                    """,
                    name: "Build view probe library",
                    inputPaths: [
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPDetails.m",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPHierarchy.m",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPImages.m",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPProbe.h",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPServer.m",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPSupport.m",
                        "$(SRCROOT)/Packages/TetherViewProbe/Probe/Sources/TVPWebText.m",
                        "$(SRCROOT)/Scripts/build-view-probe.sh",
                    ],
                    outputPaths: ["$(SRCROOT)/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib"]
                ),
                // `ViewProbeLibrary.locate` finds it in the app's Resources.
                .post(
                    script: """
                    set -euo pipefail
                    cp -f "${SRCROOT}/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib" \
                        "${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/TetherViewProbe.dylib"
                    """,
                    name: "Embed view probe library",
                    inputPaths: ["$(SRCROOT)/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib"],
                    outputPaths: ["$(BUILT_PRODUCTS_DIR)/$(UNLOCALIZED_RESOURCES_FOLDER_PATH)/TetherViewProbe.dylib"]
                ),
                // The on-device Android mirroring & multi-touch input agent (`TetherAndroidAgent.dex`),
                // built when an Android SDK and JDK are available on this Mac. Skipped cleanly otherwise.
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/Scripts/build-android-agent.sh" --optional
                    """,
                    name: "Build Android streaming agent",
                    basedOnDependencyAnalysis: false
                ),
                .post(
                    script: """
                    set -euo pipefail
                    dex="${SRCROOT}/Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex"
                    if [[ -f "$dex" ]]; then
                        cp -f "$dex" "${BUILT_PRODUCTS_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/TetherAndroidAgent.dex"
                    fi
                    """,
                    name: "Embed Android streaming agent",
                    basedOnDependencyAnalysis: false
                ),
            ],
            dependencies: [
                .package(product: "TetherCore"),
                // The fakes back `--demo`.
                .package(product: "TetherCoreTesting"),
                .package(product: "TetherAgent"),
                .package(product: "TetherHost"),
                .package(product: "TetherHubLink"),
                .package(product: "TetherAndroid"),
                .package(product: "TetherDiagnostics"),
                .package(product: "TetherInspector"),
                // The demo's Build & Run.
                .package(product: "TetherInspectorTesting"),
                .package(product: "TetherLookin"),
                .package(product: "TetherPhysical"),
                .package(product: "TetherPresentation"),
                .package(product: "TetherPrompts"),
                .package(product: "TetherRecording"),
                .package(product: "TetherRemoteHost"),
                .package(product: "TetherSimulator"),
                .package(product: "TetherTheme"),
                // Inspect Views… and the View Inspector window.
                .package(product: "TetherViewInspector"),
                // The View Inspector's Relaunch to Inspect.
                .package(product: "TetherViewProbe"),
                .package(product: "TetherWebInspector"),
                // Inspect Web Views… and the Web Inspector window.
                .package(product: "TetherWebInspectorWindows"),
                .package(product: "Sparkle"),
            ],
            settings: .settings(
                base: [
                    // The app loads Xcode's private frameworks and runs xcrun, so no sandbox.
                    "ENABLE_APP_SANDBOX": "NO",
                    "ENABLE_HARDENED_RUNTIME": "NO",
                    "SWIFT_TREAT_WARNINGS_AS_ERRORS": "YES",
                    "ASSETCATALOG_COMPILER_APPICON_NAME": "AppIcon",
                    "ASSETCATALOG_COMPILER_GLOBAL_ACCENT_COLOR_NAME": "AccentColor",
                    // Where the updater looks for new versions: the appcast attached to the latest
                    // release in the repository's GitHub Releases. A fork changes `repositoryURL`.
                    "TETHER_UPDATE_FEED_URL": .string(repositoryURL + "/releases/latest/download/appcast.xml"),
                    // Where Help ▸ Report a Bug… sends the person: the repository's new-issue page.
                    // Nothing is sent from the app; the person attaches the diagnostics and submits.
                    // Set it to "" to remove the menu item.
                    "TETHER_NEW_ISSUE_URL": .string(repositoryURL + "/issues/new"),
                    // Where the About window's "Star on GitHub" link and Settings ▸ General ▸ Source
                    // Code go. Set it to "" to remove both.
                    "TETHER_REPOSITORY_URL": .string(repositoryURL),
                    // The EdDSA public key updates are signed with (Sparkle's generate_keys prints
                    // it; see Scripts/release-mac.sh). While it is empty the updater stays off and
                    // Check for Updates… says updates are not set up in this build.
                    "TETHER_UPDATE_PUBLIC_KEY": "u2mofIntiagzWv8QYnaXyqE+GVRIohCbhFcfOeJA2ec=",
                    // The name in the Dock, notifications and privacy prompts.
                    "TETHER_DISPLAY_NAME": "Tether",
                    "MARKETING_VERSION": "0.9.0",
                    "CURRENT_PROJECT_VERSION": "19",
                ],
                configurations: [
                    // A Debug build is a different app to macOS. It never updates:
                    // `UpdateAvailability` makes no Sparkle updater in a debug build.
                    .debug(name: .debug, settings: [
                        "PRODUCT_BUNDLE_IDENTIFIER": .string(debugBundleID),
                        "TETHER_DISPLAY_NAME": "Tether Debug",
                    ]),
                    .release(name: .release, settings: [:]),
                    // Keep the executable and Swift module named Tether for bundled helpers.
                    .release(name: "Nightly", settings: [
                        "PRODUCT_BUNDLE_IDENTIFIER": .string(nightlyBundleID),
                        "TETHER_DISPLAY_NAME": "Tether Nightly",
                        "ASSETCATALOG_COMPILER_APPICON_NAME": "AppIconNightly",
                        "WRAPPER_NAME": "$(TETHER_DISPLAY_NAME).app",
                        "MARKETING_VERSION": "0.10.0",
                        "CURRENT_PROJECT_VERSION": "1",
                        "TETHER_UPDATE_FEED_URL": .string(repositoryURL + "/releases/download/nightly/appcast.xml"),
                    ]),
                ]
            )
        ),
        .target(
            name: "TetherTests",
            destinations: .macOS,
            product: .unitTests,
            bundleId: "dev.tether.TetherTests",
            deploymentTargets: deploymentTarget,
            infoPlist: .default,
            sources: ["App/Tests/**"],
            dependencies: [
                .target(name: "Tether"),
                // The iPhone app's side of the protocol, to pair with a real server in a test.
                .package(product: "TetherRemoteClient"),
            ],
            // Runs inside the Debug app, so it follows the Debug identifiers.
            settings: .settings(configurations: [
                .debug(name: .debug, settings: ["PRODUCT_BUNDLE_IDENTIFIER": .string(debugBundleID + ".tests")]),
                .release(name: .release, settings: [:]),
                .release(name: "Nightly"),
            ])
        ),
    ],
    schemes: [
        .scheme(
            name: "Tether",
            shared: true,
            buildAction: .buildAction(targets: ["Tether"]),
            testAction: .targets(["TetherTests"]),
            runAction: .runAction(
                executable: "Tether",
                arguments: .arguments(launchArguments: [
                    .launchArgument(name: "--demo", isEnabled: false),
                    .launchArgument(name: "--launched-by-agent", isEnabled: false),
                ])
            )
        ),
    ]
)
