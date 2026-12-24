import CoreGraphics
import Foundation

/// What a prompt on a device's screen is about.
public enum PromptKind: String, Hashable, Sendable, Codable, CaseIterable {
    /// An app asks for a permission; `Prompt.permission` names which.
    case permission
    /// The Face ID, Touch ID or Optic ID scan itself (not the one-time permission to use it).
    case biometric
    /// The system asks for the device passcode.
    case passcode
    /// The system asks for the Apple Account password or a sign-in.
    case appleAccount
    /// The App Store or Apple Pay asks to confirm a purchase or subscription.
    case purchase
    /// "“App” would like to paste from “Other App”".
    case allowPaste
    /// An app asks to add VPN configurations.
    case vpn
    /// A website or app offers a configuration profile.
    case profile
    /// "Open in “App”?", shown when a link or another app opens an app.
    case openInApp
    /// An alert the app on screen shows itself (`UIAlertController`, SwiftUI `.alert`).
    case appAlert
    /// An action sheet the app on screen shows itself (`.confirmationDialog`).
    case appActionSheet
    /// A system alert this package does not know. Accept and dismiss still work from the
    /// buttons' roles and positions.
    case systemAlert

    /// Whether only the person holding the device should answer: a guess would fail, cost money
    /// or hand over a secret.
    public var needsPerson: Bool {
        switch self {
        case .biometric, .passcode, .appleAccount, .purchase: true
        default: false
        }
    }

    /// Shown by the system rather than by the app on screen.
    public var isSystem: Bool {
        switch self {
        case .appAlert, .appActionSheet: false
        default: true
        }
    }
}

/// The permission a permission prompt asks for.
public enum PromptPermission: String, Hashable, Sendable, Codable, CaseIterable {
    case location
    /// "Change to Always Allow" after the app had "While Using".
    case locationAlways
    case notifications
    case criticalAlerts
    case camera
    case microphone
    case photos
    /// Add-only access to the photo library.
    case photosAddOnly
    case contacts
    case calendars
    case reminders
    case tracking
    case localNetwork
    case bluetooth
    case speechRecognition
    case mediaLibrary
    case motion
    case health
    case homeData
    case faceID
    case siri
    case nearbyInteraction
    case focus
    case phone
    case callLog
    case sms
    case storage
    case bodySensors
    /// A permission prompt whose subject is not in the vocabulary.
    case other
}

/// What a prompt's button does, as far as the package can tell.
public enum PromptButtonRole: String, Hashable, Sendable, Codable, CaseIterable {
    case allow
    case allowOnce
    case allowWhileUsing
    /// "Allow Full Access" (photos), "Share All Contacts".
    case allowFullAccess
    /// "Limit Access…", "Select Photos…", "Select Contacts".
    case limitAccess
    case dontAllow
    case ok
    case cancel
    case open
    case `continue`
    case signIn
    case delete
    case other
}

public struct PromptButton: Hashable, Sendable, Codable {
    public var label: String
    public var role: PromptButtonRole
    /// Display points, origin top-left, like `UIElement.frame`.
    public var frame: CGRect
    public var isEnabled: Bool

    public init(label: String, role: PromptButtonRole, frame: CGRect, isEnabled: Bool = true) {
        self.label = label
        self.role = role
        self.frame = frame
        self.isEnabled = isEnabled
    }

    public var center: CGPoint { CGPoint(x: frame.midX, y: frame.midY) }
}

/// How a prompt's buttons are laid out.
public enum PromptLayout: String, Hashable, Sendable, Codable {
    /// Two buttons side by side: the system puts the negative one on the left.
    case pair
    /// Buttons stacked top to bottom: the system puts the negative one last.
    case stack
    /// An action sheet near the bottom of the screen, with Cancel last.
    case sheet
    /// A passcode keypad.
    case keypad
    /// No buttons were found (a Face ID scan, for one).
    case none
}

/// A prompt or alert recognised on a device's screen.
public struct Prompt: Hashable, Sendable, Codable {
    public var kind: PromptKind
    /// Set when `kind` is `.permission`.
    public var permission: PromptPermission?
    /// The app the prompt names (“Prompts Fixture” in "“Prompts Fixture” would like to access
    /// the Camera."), or the app showing it for app alerts when the tree says.
    public var app: String?
    public var title: String?
    public var message: String?
    /// In reading order: left to right, then top to bottom.
    public var buttons: [PromptButton]
    public var layout: PromptLayout
    /// The area the prompt's elements cover.
    public var frame: CGRect
    /// True when the vocabulary recognised the title or a button, or Android resource IDs
    /// identified the buttons. Otherwise the kind comes from structure alone (`.systemAlert`,
    /// `.appAlert`, `.passcode`…), button roles are `.other`, and accept and dismiss fall back to
    /// button positions.
    public var matchedText: Bool

    public init(
        kind: PromptKind, permission: PromptPermission? = nil, app: String? = nil, title: String? = nil,
        message: String? = nil, buttons: [PromptButton], layout: PromptLayout, frame: CGRect, matchedText: Bool
    ) {
        self.kind = kind
        self.permission = permission
        self.app = app
        self.title = title
        self.message = message
        self.buttons = buttons
        self.layout = layout
        self.frame = frame
        self.matchedText = matchedText
    }

    public var needsPerson: Bool { kind.needsPerson }

    /// iOS asks for the passcode before it lets a UI test runner, Tether's included, use the device:
    /// "Enter iPhone Passcode for “XCTest”". That name is the same in every language.
    public var isForTestRunner: Bool {
        kind == .passcode && [title, message].contains { $0?.contains("XCTest") == true }
    }

    /// Stays the same while the same prompt is on screen, whatever its position: kind, title and
    /// button labels. The watcher reports a prompt once per identity.
    public var identity: String {
        ([kind.rawValue, permission?.rawValue ?? "", title ?? ""] + buttons.map(\.label)).joined(separator: "\u{1F}")
    }

    /// One line for logs and agent tools.
    public var summary: String {
        var parts: [String] = []
        switch kind {
        case .permission: parts.append("\(permission?.rawValue ?? "unknown") permission")
        default: parts.append(kind.rawValue)
        }
        if let app { parts.append("for \(app)") }
        if let title { parts.append("\"\(title)\"") }
        let buttons = self.buttons.map { "\($0.label) (\($0.role.rawValue))" }.joined(separator: ", ")
        if !buttons.isEmpty { parts.append("buttons: \(buttons)") }
        if needsPerson { parts.append("needs the person") }
        return parts.joined(separator: " ")
    }
}

/// How to answer a prompt.
public enum PromptChoice: Hashable, Sendable, Codable {
    /// The button that grants or goes ahead. See `Prompt.button(for:)` for each kind.
    case accept
    /// The button that refuses or backs out.
    case dismiss
    /// The button with this label, ignoring case and the kind of apostrophe.
    case button(String)
    /// The first button with this role.
    case role(PromptButtonRole)

    /// "accept", "dismiss", a role name ("allowOnce") or a button label.
    public init(_ text: String) {
        switch text.lowercased() {
        case "accept": self = .accept
        case "dismiss": self = .dismiss
        default:
            if let role = PromptButtonRole(rawValue: text), role != .other {
                self = .role(role)
            } else {
                self = .button(text)
            }
        }
    }
}

public enum PromptError: Error, Equatable, Sendable, LocalizedError {
    /// No prompt is on screen.
    case noPrompt
    /// The prompt needs the person holding the device; an agent must not answer it.
    case needsPerson(Prompt)
    /// No button of the prompt fits the choice.
    case noMatchingButton(PromptChoice, Prompt)
    /// More than one button could be meant; name one.
    case ambiguous(PromptChoice, Prompt)
    /// The prompt was still on screen after the tap.
    case stillShowing(Prompt)

    public var errorDescription: String? {
        switch self {
        case .noPrompt:
            "No prompt or alert is on screen."
        case .needsPerson(let prompt):
            "This prompt needs the person holding the device (\(Self.describe(prompt.kind))); it will not be answered for them. \(prompt.summary)"
        case .noMatchingButton(let choice, let prompt):
            "No button fits \(Self.describe(choice)). Buttons: \(Self.labels(prompt))."
        case .ambiguous(let choice, let prompt):
            "More than one button could be \(Self.describe(choice)); name one of: \(Self.labels(prompt))."
        case .stillShowing(let prompt):
            "The prompt is still on screen after the tap: \(prompt.summary)"
        }
    }

    private static func labels(_ prompt: Prompt) -> String {
        prompt.buttons.map { "\"\($0.label)\"" }.joined(separator: ", ")
    }

    private static func describe(_ choice: PromptChoice) -> String {
        switch choice {
        case .accept: "accept"
        case .dismiss: "dismiss"
        case .button(let label): "\"\(label)\""
        case .role(let role): "the role \(role.rawValue)"
        }
    }

    private static func describe(_ kind: PromptKind) -> String {
        switch kind {
        case .biometric: "Face ID or Touch ID"
        case .passcode: "the device passcode"
        case .appleAccount: "an Apple Account sign-in"
        case .purchase: "a purchase"
        default: kind.rawValue
        }
    }
}
