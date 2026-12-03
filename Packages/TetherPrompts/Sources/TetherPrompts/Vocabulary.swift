import Foundation

/// The words recognition looks for, for one language. Structure finds a prompt and its buttons in
/// any language; the vocabulary then names its kind, the permission, the app and each button's
/// role. Add a language by building another value and passing both to `PromptRecognizer`.
///
/// On a device in a language no vocabulary covers, a prompt is still found, with `matchedText`
/// false: system prompts come out as `.systemAlert` (a passcode keypad or a password field still
/// as `.passcode` and `.appleAccount`), app alerts as `.appAlert` or `.appActionSheet`, buttons
/// with the role `.other`, and accept and dismiss fall back to positions (see
/// `Prompt.button(for:)`). Prompts that need the person and are recognised only by text (Face ID,
/// purchases) are then not flagged, so Automation should answer only prompts with `matchedText`.
///
/// Phrases are matched after `normalize(_:)`: lowercased, curly quotes and apostrophes made
/// straight, the ellipsis character spelt as three dots, white space collapsed.
public struct PromptVocabulary: Sendable {
    /// BCP 47 code, for reports.
    public var language: String
    /// Phrases in the title or message that name a permission, most specific first.
    public var permissions: [(PromptPermission, [String])]
    /// Phrases that name other kinds of prompt, most specific first. Checked after permissions.
    public var kinds: [(PromptKind, [String])]
    /// Whole button labels and their roles.
    public var buttons: [String: PromptButtonRole]
    /// Label beginnings and their roles, for labels with a number or a name in them
    /// ("Share All 6 Contacts").
    public var buttonPrefixes: [(String, PromptButtonRole)]

    public init(
        language: String, permissions: [(PromptPermission, [String])], kinds: [(PromptKind, [String])],
        buttons: [String: PromptButtonRole], buttonPrefixes: [(String, PromptButtonRole)]
    ) {
        self.language = language
        self.permissions = permissions
        self.kinds = kinds
        self.buttons = buttons
        self.buttonPrefixes = buttonPrefixes
    }

    /// The role of a button with this label, or nil when the vocabulary does not know it.
    public func role(ofButton label: String) -> PromptButtonRole? {
        let label = Self.normalize(label)
        if let role = buttons[label] { return role }
        return buttonPrefixes.first { label.hasPrefix($0.0) }?.1
    }

    /// The permission named in `text`, if any.
    public func permission(in text: String) -> PromptPermission? {
        let text = Self.normalize(text)
        return permissions.first { $0.1.contains(where: text.contains) }?.0
    }

    /// The kind named in `text`, if any, other than a permission.
    public func kind(in text: String) -> PromptKind? {
        let text = Self.normalize(text)
        return kinds.first { $0.1.contains(where: text.contains) }?.0
    }

    public static func normalize(_ text: String) -> String {
        var result = text.lowercased()
        for (from, to) in [("\u{2019}", "'"), ("\u{2018}", "'"), ("\u{201C}", "\""), ("\u{201D}", "\""), ("\u{2026}", "..."), ("\u{00A0}", " ")] {
            result = result.replacingOccurrences(of: from, with: to)
        }
        return result.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// iOS 26 English. The phrases marked "seen" were read from a simulator by the live check;
    /// the others come from the system's wording on devices and are matched by text only.
    public static let english = PromptVocabulary(
        language: "en",
        permissions: [
            // Seen: "Allow “App” to use your location?"; on devices also "to also use your location even when…".
            (.locationAlways, ["change to always allow", "even when you are not using the app", "even when you're not using the app"]),
            (.location, ["to use your location", "use your location"]),
            // Seen: "“App” Would Like to Send You Notifications".
            (.criticalAlerts, ["send you critical alerts"]),
            (.notifications, ["send you notifications"]),
            // Seen: "“App” would like to access the Camera." (and the Microphone).
            (.camera, ["access the camera"]),
            (.microphone, ["access the microphone"]),
            // Seen: "“App” would like full access to your Photo Library."; add-only on devices:
            // "“App” would like to add to your Photos".
            (.photosAddOnly, ["add to your photos", "add to your photo library"]),
            (.photos, ["your photo library", "access your photos"]),
            // Seen: "“App” would like to access your Contacts." then "How do you want to share contacts?".
            (.contacts, ["your contacts", "share contacts"]),
            (.calendars, ["your calendar", "full access to your calendar", "add events to your calendar"]),
            (.reminders, ["your reminders"]),
            (.tracking, ["track your activity across other companies"]),
            (.localNetwork, ["devices on your local network", "local network"]),
            (.bluetooth, ["use bluetooth"]),
            (.speechRecognition, ["speech recognition"]),
            (.mediaLibrary, ["apple music", "your media library", "your music"]),
            (.motion, ["motion & fitness", "motion and fitness"]),
            (.health, ["health data", "access health"]),
            (.homeData, ["home data", "your home accessories"]),
            (.faceID, ["to use face id"]),
            (.siri, ["use siri"]),
            (.nearbyInteraction, ["nearby devices", "interact with nearby"]),
            (.focus, ["your focus status"]),
        ],
        kinds: [
            (.allowPaste, ["would like to paste from", "allow paste"]),
            (.vpn, ["vpn configuration"]),
            (.profile, ["configuration profile", "profile downloaded", "install profile"]),
            (.openInApp, ["open in \""]),
            (.purchase, [
                "confirm with side button", "double-click to pay", "double click to pay", "confirm your in-app purchase",
                "confirm subscription", "confirm purchase", "you're all set", "touch id to purchase", "face id to purchase",
            ]),
            (.appleAccount, [
                "apple account", "apple id", "sign in to the app store", "sign in to itunes", "itunes store password",
                "enter the password for",
            ]),
            (.passcode, ["enter passcode", "enter iphone passcode", "enter ipad passcode", "passcode required"]),
            (.biometric, ["face id", "touch id", "optic id"]),
        ],
        buttons: [
            "allow": .allow,
            "allow paste": .allow,
            "change to always allow": .allow,
            "allow once": .allowOnce,
            "allow while using app": .allowWhileUsing,
            "allow full access": .allowFullAccess,
            "limit access...": .limitAccess,
            "limit access": .limitAccess,
            "select photos...": .limitAccess,
            "select contacts": .limitAccess,
            "keep add only access": .limitAccess,
            "don't allow": .dontAllow,
            "don't allow paste": .dontAllow,
            "ask app not to track": .dontAllow,
            "keep only while using": .dontAllow,
            "ok": .ok,
            "cancel": .cancel,
            "not now": .cancel,
            "close": .cancel,
            "ignore": .cancel,
            "later": .cancel,
            "open": .open,
            "continue": .continue,
            "sign in": .signIn,
            "delete": .delete,
        ],
        buttonPrefixes: [
            ("share all", .allowFullAccess),
            ("allow access to all", .allowFullAccess),
            ("select ", .limitAccess),
        ]
    )
}
