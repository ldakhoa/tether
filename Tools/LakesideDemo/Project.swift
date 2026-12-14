import ProjectDescription

// Lakeside, the made-up booking app Tether's demos and tests run against: an iPhone and iPad app
// and an independent Apple Watch app. This project exists so Tether's Build & Run (and Xcode) has
// a real project to build; `build-ios.sh` and `build-watchos.sh` build the same sources without it.
//
//   tuist generate --path Tools/LakesideDemo --no-open
//
// Schemes: `Lakeside` (the iOS app) and `Lakeside Watch` (the watch app, whose test action runs
// the UI tests in WatchUITests/). Simulator builds need no
// team: the project signs ad hoc. A build for a real device takes the team from the environment on
// the command line, as Tether's own scripts do, and it is never written here:
//
//   xcodebuild -workspace Tools/LakesideDemo/Lakeside.xcworkspace -scheme Lakeside \
//       -destination generic/platform=iOS DEVELOPMENT_TEAM="$TETHER_DEVELOPMENT_TEAM" \
//       CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" -allowProvisioningUpdates

let project = Project(
    name: "Lakeside",
    options: .options(
        automaticSchemesOptions: .disabled,
        disableBundleAccessors: true,
        disableSynthesizedResourceAccessors: true
    ),
    settings: .settings(
        base: [
            "SWIFT_VERSION": "6.0",
            "SWIFT_STRICT_CONCURRENCY": "complete",
            "SWIFT_TREAT_WARNINGS_AS_ERRORS": "YES",
            "CODE_SIGN_IDENTITY": "-",
            "CODE_SIGN_STYLE": "Manual",
            "DEVELOPMENT_TEAM": "",
            "MARKETING_VERSION": "1.0",
            "CURRENT_PROJECT_VERSION": "1",
            "ENABLE_USER_SCRIPT_SANDBOXING": "YES",
        ]
    ),
    targets: [
        .target(
            name: "Lakeside",
            destinations: [.iPhone, .iPad],
            product: .app,
            productName: "LakesideDemo",
            bundleId: "com.example.LakesideDemo",
            deploymentTargets: .iOS("26.0"),
            infoPlist: .file(path: "iOS/Info.plist"),
            sources: ["iOS/Sources/**", "Shared/**"],
            resources: [
                "iOS/Resources/**",
                "Assets/cabin.webp",
                "Assets/lake.webp",
                "Assets/house-rules.html",
            ],
            settings: .settings(
                base: [
                    "TARGETED_DEVICE_FAMILY": "1,2",
                    // The catalog holds the app icon only; the accent colour is set in code.
                    "ASSETCATALOG_COMPILER_GLOBAL_ACCENT_COLOR_NAME": "",
                ]
            )
        ),
        .target(
            name: "LakesideWatch",
            destinations: [.appleWatch],
            product: .app,
            productName: "LakesideWatch",
            bundleId: "com.example.LakesideDemo.watchkitapp",
            // The oldest watchOS this Xcode builds for that a watch simulator runtime commonly
            // has installed; the app uses nothing newer.
            deploymentTargets: .watchOS("10.0"),
            infoPlist: .file(path: "Watch/Info.plist"),
            sources: ["Watch/Sources/**", "Shared/**"],
            resources: ["Watch/Resources/**"]
        ),
        .target(
            name: "LakesideWatchUITests",
            destinations: [.appleWatch],
            product: .uiTests,
            bundleId: "com.example.LakesideDemo.watchkitapp.uitests",
            deploymentTargets: .watchOS("10.0"),
            infoPlist: nil,
            sources: ["WatchUITests/**"],
            dependencies: [.target(name: "LakesideWatch")],
            settings: .settings(
                base: [
                    "GENERATE_INFOPLIST_FILE": "YES",
                ]
            )
        ),
    ],
    schemes: [
        .scheme(
            name: "Lakeside",
            shared: true,
            buildAction: .buildAction(targets: ["Lakeside"]),
            runAction: .runAction(executable: "Lakeside")
        ),
        .scheme(
            name: "Lakeside Watch",
            shared: true,
            buildAction: .buildAction(targets: ["LakesideWatch"]),
            testAction: .targets(["LakesideWatchUITests"]),
            runAction: .runAction(executable: "LakesideWatch")
        ),
    ]
)
