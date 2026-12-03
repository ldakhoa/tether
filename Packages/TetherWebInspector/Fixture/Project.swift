import ProjectDescription

/// A tiny UIKit app with an inspectable `WKWebView` that loads bundled HTML, for the live check of
/// TetherWebInspector (`live-check.sh`). Launched with `-notInspectable`, its web view is not
/// inspectable, which shows how a listing looks for such an app.
let project = Project(
    name: "WebFixture",
    targets: [
        .target(
            name: "WebFixture",
            destinations: [.iPhone],
            product: .app,
            bundleId: "dev.tether.WebFixture",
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
            resources: ["Resources/**"],
            settings: .settings(base: ["SWIFT_VERSION": "6.0"])
        )
    ]
)
