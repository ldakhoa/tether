import ProjectDescription

/// A small SwiftUI app that raises every prompt TetherPrompts recognises on a simulator: one
/// button per permission, app alerts with two and three buttons, an action sheet and a Face ID
/// request. A label per permission shows its current state, so the live check (`live-check.sh`)
/// can prove from the accessibility tree that an answer took effect. It registers the
/// `tetherprompts` URL scheme for the "Open in" prompt.
let project = Project(
    name: "PromptsFixture",
    targets: [
        .target(
            name: "PromptsFixture",
            destinations: [.iPhone],
            product: .app,
            bundleId: "dev.tether.PromptsFixture",
            deploymentTargets: .iOS("18.0"),
            infoPlist: .extendingDefault(with: [
                "CFBundleDisplayName": "Prompts Fixture",
                "UILaunchScreen": [:],
                "CFBundleURLTypes": [
                    ["CFBundleURLName": "dev.tether.PromptsFixture", "CFBundleURLSchemes": ["tetherprompts"]]
                ],
                "NSLocationWhenInUseUsageDescription": "The fixture asks for your location to test the location prompt.",
                "NSCameraUsageDescription": "The fixture asks for the camera to test the camera prompt.",
                "NSMicrophoneUsageDescription": "The fixture asks for the microphone to test the microphone prompt.",
                "NSPhotoLibraryUsageDescription": "The fixture asks for your photos to test the photos prompt.",
                "NSPhotoLibraryAddUsageDescription": "The fixture asks to add photos to test the add-only prompt.",
                "NSContactsUsageDescription": "The fixture asks for your contacts to test the contacts prompt.",
                "NSCalendarsFullAccessUsageDescription": "The fixture asks for your calendars to test the calendars prompt.",
                "NSRemindersFullAccessUsageDescription": "The fixture asks for your reminders to test the reminders prompt.",
                "NSUserTrackingUsageDescription": "The fixture asks to track you to test the tracking prompt.",
                "NSLocalNetworkUsageDescription": "The fixture looks for devices to test the local network prompt.",
                "NSBonjourServices": ["_tetherfixture._tcp"],
                "NSBluetoothAlwaysUsageDescription": "The fixture asks for Bluetooth to test the Bluetooth prompt.",
                "NSSpeechRecognitionUsageDescription": "The fixture asks for speech recognition to test its prompt.",
                "NSAppleMusicUsageDescription": "The fixture asks for your media library to test its prompt.",
                "NSFaceIDUsageDescription": "The fixture uses Face ID to test the Face ID prompt.",
            ]),
            sources: ["Sources/**"],
            settings: .settings(base: ["SWIFT_VERSION": "6.0"])
        )
    ]
)
