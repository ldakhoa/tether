import ProjectDescription

// Tether for iPhone and iPad: shows and controls the simulators Tether serves from a Mac.
//
//   Scripts/build-remote-core.sh   once, before generating (builds the Rust protocol)
//   tuist generate --path iOS
//
// The project's own settings match the Mac app's: Swift 6 language mode, complete concurrency
// checking, warnings as errors, ad hoc signing so it runs in the Simulator without a team.
//
// Putting it on a real iPhone or iPad: Scripts/install-ios-app.sh signs it for your team (taken
// from TETHER_DEVELOPMENT_TEAM, never written here) and installs it. The bundle identifier prefix
// is the TETHER_IOS_BUNDLE_PREFIX build setting (dev.tether unless the script's environment
// overrides it), for teams that cannot register dev.tether.
//
// The App Store build: Xcode Cloud runs ci_scripts/ci_post_clone.sh, which generates this project
// and archives the TetherMobile scheme. The store's bundle identifier is whoever publishes the
// app's own, so it is read from the environment when the project is generated
// (TUIST_TETHER_IOS_BUNDLE_ID, a variable of the Xcode Cloud workflow) and never written here.

let deploymentTarget: DeploymentTargets = .iOS("26.0")

// The same version as the Mac app and the command-line tool (Project.swift, Core/Cargo.toml);
// change the three together.
let version = "0.8.0"

let bundleID = Environment.tetherIosBundleId.getString(default: "$(TETHER_IOS_BUNDLE_PREFIX).Tether.ios")

let project = Project(
    name: "TetherMobile",
    options: .options(
        automaticSchemesOptions: .disabled,
        disableBundleAccessors: true,
        disableSynthesizedResourceAccessors: true
    ),
    packages: [
        .package(path: "../Packages/TetherRemote"),
    ],
    settings: .settings(
        base: [
            "SWIFT_VERSION": "6.0",
            "SWIFT_STRICT_CONCURRENCY": "complete",
            "IPHONEOS_DEPLOYMENT_TARGET": "26.0",
            "CODE_SIGN_IDENTITY": "-",
            "CODE_SIGN_STYLE": "Manual",
            "DEVELOPMENT_TEAM": "",
            "TETHER_IOS_BUNDLE_PREFIX": "dev.tether",
            "MARKETING_VERSION": .string(version),
            // Xcode Cloud numbers its builds itself.
            "CURRENT_PROJECT_VERSION": "1",
            // The Rust library is built for Apple silicon Simulators only (Scripts/build-remote-core.sh).
            "EXCLUDED_ARCHS[sdk=iphonesimulator*]": "x86_64",
        ]
    ),
    targets: [
        .target(
            name: "TetherMobile",
            destinations: [.iPhone, .iPad],
            product: .app,
            productName: "Tether",
            bundleId: bundleID,
            deploymentTargets: deploymentTarget,
            infoPlist: .extendingDefault(with: [
                "CFBundleDisplayName": "Tether",
                "CFBundleShortVersionString": "$(MARKETING_VERSION)",
                "CFBundleVersion": "$(CURRENT_PROJECT_VERSION)",
                "UILaunchScreen": ["UIColorName": ""],
                "UIApplicationSceneManifest": [
                    "UIApplicationSupportsMultipleScenes": true,
                ],
                "UISupportedInterfaceOrientations": [
                    "UIInterfaceOrientationPortrait",
                    "UIInterfaceOrientationLandscapeLeft",
                    "UIInterfaceOrientationLandscapeRight",
                ],
                "UISupportedInterfaceOrientations~ipad": [
                    "UIInterfaceOrientationPortrait",
                    "UIInterfaceOrientationPortraitUpsideDown",
                    "UIInterfaceOrientationLandscapeLeft",
                    "UIInterfaceOrientationLandscapeRight",
                ],
                // Finding and talking to the Mac on the local network.
                "NSLocalNetworkUsageDescription": "Tether finds your Mac on the local network and shows its simulators.",
                "NSBonjourServices": ["_tether-remote._tcp"],
                // Saving screenshots, only when asked.
                "NSPhotoLibraryAddUsageDescription": "Tether saves screenshots of a simulator to your photo library when you ask it to.",
                // Scanning the pairing QR code the Mac shows.
                "NSCameraUsageDescription": "Tether scans the pairing code your Mac shows.",
                // The QR code is also a link the Camera app can open.
                "CFBundleURLTypes": [
                    [
                        "CFBundleURLName": "$(PRODUCT_BUNDLE_IDENTIFIER).pair",
                        "CFBundleURLSchemes": ["tether-remote"],
                    ],
                ],
            ]),
            sources: ["Sources/**"],
            resources: [
                "Resources/**",
                // The demo's pictures of the Lakeside sample app (DemoMac.swift), shared with the
                // Mac app's demo: its iPhone, iPad and watch screens.
                "../App/DemoScreens/lakeside-iphone*",
                "../App/DemoScreens/lakeside-ipad*",
                "../App/DemoScreens/lakeside-watch*",
            ],
            scripts: [
                // Builds the Rust protocol when it changed; a no-op otherwise. A clean checkout runs
                // it once before `tuist generate`, because the package's XCFramework must exist.
                // The app needs the Swift bindings only, not the browser page the Mac serves.
                .pre(
                    script: """
                    set -euo pipefail
                    if [[ "${CONFIGURATION}" != Release ]]; then export TETHER_RUST_FAST=1; fi
                    "${SRCROOT}/../Scripts/build-remote-core.sh" --native-only
                    """,
                    name: "Build Rust remote protocol",
                    inputPaths: ["$(SRCROOT)/../Core/Cargo.lock", "$(SRCROOT)/../Core/crates/tether-remote", "$(SRCROOT)/../Core/crates/tether-remote-ffi"],
                    outputPaths: [],
                    basedOnDependencyAnalysis: false
                ),
            ],
            dependencies: [
                .package(product: "TetherRemoteClient"),
            ],
            settings: .settings(
                base: [
                    "SWIFT_TREAT_WARNINGS_AS_ERRORS": "YES",
                    "ASSETCATALOG_COMPILER_APPICON_NAME": "AppIcon",
                    "ASSETCATALOG_COMPILER_GLOBAL_ACCENT_COLOR_NAME": "AccentColor",
                    "TARGETED_DEVICE_FAMILY": "1,2",
                    "ENABLE_USER_SCRIPT_SANDBOXING": "NO",
                ]
            )
        ),
        .target(
            name: "TetherMobileUITests",
            destinations: [.iPhone, .iPad],
            product: .uiTests,
            bundleId: "\(bundleID).UITests",
            deploymentTargets: deploymentTarget,
            infoPlist: .default,
            sources: ["UITests/**"],
            dependencies: [
                .target(name: "TetherMobile"),
            ],
            settings: .settings(base: ["SWIFT_TREAT_WARNINGS_AS_ERRORS": "YES"])
        ),
    ],
    schemes: [
        .scheme(
            name: "TetherMobile",
            shared: true,
            buildAction: .buildAction(targets: ["TetherMobile"]),
            testAction: .targets(["TetherMobileUITests"]),
            runAction: .runAction(executable: "TetherMobile"),
            archiveAction: .archiveAction(configuration: "Release")
        ),
    ]
)
