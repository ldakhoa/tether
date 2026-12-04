import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherInspector

/// An accessibility service that answers with a scripted report and reading order, and records
/// what it was asked. `demo()` describes a small screen with a few problems, for the demo and
/// screenshots.
public final class FakeAccessibilityService: AccessibilityService {
    private struct State {
        var report: AccessibilityAuditReport
        var stops: [VoiceOverStop]
        /// Replaces `stops` after the next activation: the screen the tap opened.
        var stopsAfterActivation: [VoiceOverStop]?
        var failure: String?
        var audits: [AccessibilityAuditOptions] = []
        var activations: [CGPoint] = []
    }

    private let state: Mutex<State>

    public init(report: AccessibilityAuditReport = .init(issues: [], elementsChecked: 0), stops: [VoiceOverStop] = []) {
        state = Mutex(State(report: report, stops: stops))
    }

    // MARK: Test control

    public func setReport(_ report: AccessibilityAuditReport) { state.withLock { $0.report = report } }
    public func setStops(_ stops: [VoiceOverStop]) { state.withLock { $0.stops = stops } }
    /// After the next `activate`, `voiceOverStops` returns `stops`.
    public func openOnActivation(_ stops: [VoiceOverStop]) { state.withLock { $0.stopsAfterActivation = stops } }
    /// Makes every call throw this message; nil lets them work again.
    public func fail(with message: String?) { state.withLock { $0.failure = message } }
    public var audits: [AccessibilityAuditOptions] { state.withLock { $0.audits } }
    public var activations: [CGPoint] { state.withLock { $0.activations } }

    // MARK: AccessibilityService

    public func audit(_ session: any DeviceSession, options: AccessibilityAuditOptions) async throws -> AccessibilityAuditReport {
        try state.withLock { state in
            state.audits.append(options)
            if let failure = state.failure { throw DeviceError.operationFailed(failure) }
            return state.report
        }
    }

    public func voiceOverStops(_ session: any DeviceSession) async throws -> [VoiceOverStop] {
        try state.withLock { state in
            if let failure = state.failure { throw DeviceError.operationFailed(failure) }
            return state.stops
        }
    }

    public func activate(_ session: any DeviceSession, at point: CGPoint) async throws {
        try state.withLock { state in
            if let failure = state.failure { throw DeviceError.operationFailed(failure) }
            state.activations.append(point)
            if let next = state.stopsAfterActivation {
                state.stops = next
                state.stopsAfterActivation = nil
            }
        }
    }

    // MARK: Demo

    /// A sign-in screen with an unlabeled close button, a small "Help" button, faint footer text
    /// and two buttons both called "Edit".
    public static func demo() -> FakeAccessibilityService {
        let close = AccessibilityAuditElement(role: "Button", identifier: "closeButton", frame: CGRect(x: 342, y: 62, width: 44, height: 44))
        let help = AccessibilityAuditElement(role: "Button", label: "Help", frame: CGRect(x: 24, y: 400, width: 30, height: 30))
        let footer = AccessibilityAuditElement(
            role: "StaticText", label: "By signing in you agree to the terms.", frame: CGRect(x: 24, y: 760, width: 354, height: 18)
        )
        let editName = AccessibilityAuditElement(role: "Button", label: "Edit", frame: CGRect(x: 300, y: 200, width: 78, height: 44))
        let editEmail = AccessibilityAuditElement(role: "Button", label: "Edit", frame: CGRect(x: 300, y: 260, width: 78, height: 44))
        let issues = [
            AccessibilityIssue(
                id: "label-1", check: "label", severity: .error, elements: [close], title: "Control without a label",
                why: "VoiceOver reads only the kind of control (\"Button\"), so someone who cannot see the screen cannot tell what it does.",
                fix: "Set an accessibility label that says what the control does, such as \"Close\".",
                detail: "Identifier: closeButton"
            ),
            AccessibilityIssue(
                id: "contrast-1", check: "contrast", severity: .error, elements: [footer],
                title: "Text contrast is about 2.8:1, below 4.5:1",
                why: "Low-contrast text is hard to read for people with low vision and for anyone in bright light.",
                fix: "Darken the text or lighten its background; system colours such as secondaryLabel adapt for you.",
                detail: "Estimated from the screenshot: #9A9A9A on #FFFFFF, text about 13 pt", isEstimate: true
            ),
            AccessibilityIssue(
                id: "duplicate-label-1", check: "duplicate-label", severity: .warning, elements: [editName, editEmail],
                title: "2 controls are all called “Edit”",
                why: "Someone moving through the screen with VoiceOver cannot tell these apart.",
                fix: "Make each label say what is different, such as \"Edit Name\" and \"Edit Email\"."
            ),
            AccessibilityIssue(
                id: "touch-target-1", check: "touch-target", severity: .warning, elements: [help],
                title: "Touch target is 30×30 pt, smaller than 44×44 pt",
                why: "Small targets are hard to hit for people with limited dexterity.",
                fix: "Make the tappable area at least 44×44 pt."
            ),
        ]
        let report = AccessibilityAuditReport(
            issues: issues, elementsChecked: 14, contrastChecked: 6,
            notes: ["Contrast ratios are estimates read from the screenshot's pixels, not from the colours the app set."],
            text: "Accessibility audit: 2 errors, 2 warnings, no notices among 14 elements on screen."
        )
        let stops = [
            VoiceOverStop(role: "Button", identifier: "closeButton", frame: close.frame, label: nil, traits: ["Button"], announcement: "Button"),
            VoiceOverStop(
                role: "Heading", frame: CGRect(x: 24, y: 120, width: 200, height: 34), label: "Welcome back", traits: ["Heading"],
                announcement: "Welcome back, Heading", isHeading: true
            ),
            VoiceOverStop(role: "StaticText", frame: CGRect(x: 24, y: 206, width: 200, height: 22), label: "Name", announcement: "Name"),
            VoiceOverStop(role: "Button", frame: editName.frame, label: "Edit", traits: ["Button"], announcement: "Edit, Button"),
            VoiceOverStop(role: "StaticText", frame: CGRect(x: 24, y: 266, width: 200, height: 22), label: "Email", announcement: "Email"),
            VoiceOverStop(role: "Button", frame: editEmail.frame, label: "Edit", traits: ["Button"], announcement: "Edit, Button"),
            VoiceOverStop(
                role: "CheckBox", frame: CGRect(x: 24, y: 330, width: 354, height: 44), label: "Remember me", value: "On",
                traits: ["Switch button"], hint: "Double tap to toggle.", announcement: "Remember me, On, Switch button. Double tap to toggle."
            ),
            VoiceOverStop(role: "Button", frame: help.frame, label: "Help", traits: ["Button"], announcement: "Help, Button"),
            VoiceOverStop(role: "StaticText", frame: footer.frame, label: footer.label, announcement: footer.label!),
        ]
        return FakeAccessibilityService(report: report, stops: stops)
    }
}

/// Remembers what it was asked to say instead of saying it.
@MainActor
public final class RecordingSpeaker: AnnouncementSpeaker {
    public private(set) var spoken: [String] = []
    public private(set) var stops = 0

    public init() {}

    public func speak(_ text: String) { spoken.append(text) }
    public func stop() { stops += 1 }
}
