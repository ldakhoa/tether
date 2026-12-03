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

let deploymentTarget: DeploymentTargets = .iOS("26.0")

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
            bundleId: "$(TETHER_IOS_BUNDLE_PREFIX).Tether.ios",
            deploymentTargets: deploymentTarget,
            infoPlist: .extendingDefault(with: [
                "CFBundleDisplayName": "Tether",
                "CFBundleShortVersionString": "0.1.0",
                "CFBundleVersion": "1",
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
            resources: ["Resources/**"],
            scripts: [
                // Builds the Rust protocol when it changed; a no-op otherwise. A clean checkout runs
                // it once before `tuist generate`, because the package's XCFramework must exist.
                .pre(
                    script: """
                    set -euo pipefail
                    "${SRCROOT}/../Scripts/build-remote-core.sh"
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
            bundleId: "$(TETHER_IOS_BUNDLE_PREFIX).Tether.ios.UITests",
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
            runAction: .runAction(executable: "TetherMobile")
        ),
    ]
)
