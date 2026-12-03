import ProjectDescription

/// A tiny UIKit app that embeds LookinServer, for the live check of TetherLookin and the
/// `lookin_*` tools (`live-check.sh`). LookinServer's package compiles to nothing outside Debug.
let project = Project(
    name: "LookinFixture",
    packages: [
        .remote(url: "https://github.com/QMUI/LookinServer", requirement: .exact("1.2.8"))
    ],
    targets: [
        .target(
            name: "LookinFixture",
            destinations: [.iPhone],
            product: .app,
            bundleId: "dev.tether.LookinFixture",
            deploymentTargets: .iOS("17.0"),
            infoPlist: .extendingDefault(with: [
                "UILaunchScreen": [:],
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
            dependencies: [.package(product: "LookinServer")],
            settings: .settings(base: ["SWIFT_VERSION": "6.0"])
        )
    ]
)
