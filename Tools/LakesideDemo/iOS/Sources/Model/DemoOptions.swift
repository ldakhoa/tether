import UIKit

/// How Reserve ends when the app decides the booking itself.
enum Scenario: String, Sendable {
    case success, reject, offline, slow
}

enum Appearance: String, Sendable {
    case system, light, dark

    var interfaceStyle: UIUserInterfaceStyle {
        switch self {
        case .system: .unspecified
        case .light: .light
        case .dark: .dark
        }
    }
}

/// The screen a launch or a link starts on. Every value but `start` starts signed in.
enum StartScreen: String, Sendable {
    /// Sign in, or the listing when signed in.
    case start
    case stays
    /// Your trip, as after a booking that succeeded.
    case trip
    /// House rules.
    case rules
    /// Check in (iOS only: the camera).
    case checkin
}

/// `-LakesideConfirm`: whether Reserve first asks for Face ID (or Touch ID).
enum ConfirmMode: String, Sendable {
    case none, biometrics
}

enum Photo: Int, CaseIterable, Identifiable, Sendable {
    case cabin, lake

    var id: Int { rawValue }

    var name: String {
        switch self {
        case .cabin: "cabin"
        case .lake: "lake"
        }
    }

    /// The photo's description, in English: the views translate it.
    var caption: String {
        switch self {
        case .cabin: "Wooden cabin on a lake below the mountains"
        case .lake: "Rowing boat on a turquoise mountain lake"
        }
    }

    @MainActor static let images: [Photo: UIImage] = {
        var images: [Photo: UIImage] = [:]
        for photo in Photo.allCases {
            if let url = Bundle.main.url(forResource: photo.name, withExtension: "webp"),
               let image = UIImage(contentsOfFile: url.path) {
                images[photo] = image
            }
        }
        return images
    }()
}

/// Everything a launch can set: `-Lakeside<Name> <value>` launch arguments, or the query items of
/// `lakeside-demo://configure` (the same names without `-Lakeside`, in any case).
struct DemoOptions: Equatable, Sendable {
    var signedIn = false
    var scenario = Scenario.success
    var server: URL?
    var favorite = false
    var appearance = Appearance.system
    var smallSaveButton = false
    var photo = Photo.cabin
    var screen = StartScreen.start
    /// Keep the session in the Keychain and bookings in `Documents/trips.json`. Off, the app
    /// reads and writes nothing.
    var remember = false
    /// Three faults for the accessibility audit on the listing.
    var auditFaults = false
    /// The language of the app's own texts.
    var language = LanguageChoice.system
    /// Whether Reserve asks for biometrics before it books.
    var confirm = ConfirmMode.none

    init() {}

    init(launchArguments: [String]) {
        self.init()
        var values: [String: String] = [:]
        var index = launchArguments.startIndex
        while index < launchArguments.endIndex {
            let argument = launchArguments[index]
            let next = launchArguments.index(after: index)
            if argument.hasPrefix("-Lakeside"), next < launchArguments.endIndex {
                values[String(argument.dropFirst("-Lakeside".count))] = launchArguments[next]
                index = launchArguments.index(after: next)
            } else {
                index = next
            }
        }
        apply(values)
    }

    mutating func apply(_ values: [String: String]) {
        for (key, value) in values {
            switch key.lowercased() {
            case "signedin": signedIn = Self.flag(value) ?? signedIn
            case "scenario": scenario = Scenario(rawValue: value.lowercased()) ?? scenario
            case "server":
                server = ["", "none", "off"].contains(value.lowercased()) ? nil : URL(string: value)
            case "favorite": favorite = Self.flag(value) ?? favorite
            case "appearance": appearance = Appearance(rawValue: value.lowercased()) ?? appearance
            case "smallsavebutton": smallSaveButton = Self.flag(value) ?? smallSaveButton
            case "photo": photo = Photo.allCases.first { $0.name == value.lowercased() } ?? photo
            case "screen": screen = StartScreen(rawValue: value.lowercased()) ?? screen
            case "remember": remember = Self.flag(value) ?? remember
            case "auditfaults": auditFaults = Self.flag(value) ?? auditFaults
            case "language": language = LanguageChoice(rawValue: value.lowercased()) ?? language
            case "confirm": confirm = ConfirmMode(rawValue: value.lowercased()) ?? confirm
            default: break
            }
        }
    }

    static func flag(_ value: String) -> Bool? {
        switch value.lowercased() {
        case "yes", "true", "1", "on": true
        case "no", "false", "0", "off": false
        default: nil
        }
    }
}
