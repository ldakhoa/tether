import ProjectDescription

/// A tiny UIKit and SwiftUI app for the live check of the view probe (`live-check.sh`). It links
/// nothing of Tether's: the probe is inserted when the app is launched, as Tether does.
let project = Project(
    name: "ViewProbeFixture",
    targets: [
        .target(
            name: "ViewProbeFixture",
            destinations: [.iPhone],
            product: .app,
            bundleId: "dev.tether.ViewProbeFixture",
            deploymentTargets: .iOS("17.0"),
            infoPlist: .extendingDefault(with: [
                "CFBundleDisplayName": "Probe Fixture",
                "UILaunchScreen": [:],
                // `simctl openurl` with this scheme brings the app back to the foreground.
                "CFBundleURLTypes": [["CFBundleURLSchemes": ["tvpfixture"]]],
                "UIApplicationSceneManifest": [
                    "UIApplicationSupportsMultipleScenes": false,
                    "UISceneConfigurations": [
                        "UIWindowSceneSessionRoleApplication": [
                            [
                                "UISceneConfigurationName": "Default",
                                "UISceneDelegateClassName": "$(PRODUCT_MODULE_NAME).SceneDelegate",
                            ]
                        ]
                    ],
                ],
            ]),
            sources: ["Sources/**"],
            settings: .settings(base: ["SWIFT_VERSION": "6.0"])
        )
    ]
)
