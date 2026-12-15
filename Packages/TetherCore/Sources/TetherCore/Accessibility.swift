import CoreGraphics
import Foundation

// The accessibility audit and the VoiceOver navigator, shared by the Accessibility tab and
// the app's implementation of them.

/// Audits a screen and reads it the way VoiceOver would. The app's implementation runs Tether's
/// core, the same code as the `accessibility_audit` agent tool, so the tab and an agent agree.
///
/// Frames and points are upright display points: the screen as the person sees it, the space
/// the canvas highlights use.
public protocol AccessibilityService: Sendable {
    var elementAction: ElementActionHandler? { get }
    func audit(_ session: any DeviceSession, options: AccessibilityAuditOptions) async throws -> AccessibilityAuditReport
    /// The elements VoiceOver would stop on, in its order.
    func voiceOverStops(_ session: any DeviceSession) async throws -> [VoiceOverStop]
    /// Taps `point`, as VoiceOver's double tap activates the element there.
    func activate(_ session: any DeviceSession, at point: CGPoint) async throws
}

extension AccessibilityService {
    public var elementAction: ElementActionHandler? { nil }
}

public struct AccessibilityAuditOptions: Hashable, Sendable {
    /// Estimate text contrast from a screenshot.
    public var contrast: Bool
    /// Switch to the largest accessibility text size for a few seconds, read the screen again
    /// and switch back.
    public var largestText: Bool

    public init(contrast: Bool = true, largestText: Bool = false) {
        self.contrast = contrast
        self.largestText = largestText
    }
}

public enum AccessibilitySeverity: String, CaseIterable, Comparable, Sendable {
    case error
    case warning
    case notice

    public static func < (lhs: Self, rhs: Self) -> Bool {
        allCases.firstIndex(of: lhs)! < allCases.firstIndex(of: rhs)!
    }
}

/// An element an issue is about.
public struct AccessibilityAuditElement: Hashable, Sendable {
    public var role: String
    public var label: String?
    public var identifier: String?
    public var frame: CGRect

    public init(role: String, label: String? = nil, identifier: String? = nil, frame: CGRect) {
        self.role = role
        self.label = label
        self.identifier = identifier
        self.frame = frame
    }

    /// `Button “Close”`, `Button #close`, or just the role.
    public var name: String {
        if let label { return "\(role) “\(label)”" }
        if let identifier { return "\(role) #\(identifier)" }
        return role
    }
}

public struct AccessibilityIssue: Identifiable, Hashable, Sendable {
    /// Unique within a report, such as `touch-target-2`.
    public var id: String
    /// `label`, `touch-target`, `contrast`, `image`, `duplicate-label` or `large-text`.
    public var check: String
    public var severity: AccessibilitySeverity
    public var elements: [AccessibilityAuditElement]
    public var title: String
    public var why: String
    public var fix: String
    public var detail: String?
    /// The finding rests on an estimate (contrast read from the screenshot's pixels).
    public var isEstimate: Bool

    public init(
        id: String, check: String, severity: AccessibilitySeverity, elements: [AccessibilityAuditElement],
        title: String, why: String, fix: String, detail: String? = nil, isEstimate: Bool = false
    ) {
        self.id = id
        self.check = check
        self.severity = severity
        self.elements = elements
        self.title = title
        self.why = why
        self.fix = fix
        self.detail = detail
        self.isEstimate = isEstimate
    }
}

public struct AccessibilityAuditReport: Hashable, Sendable {
    /// Errors, then warnings, then notices; top to bottom within each.
    public var issues: [AccessibilityIssue]
    public var elementsChecked: Int
    public var contrastChecked: Int
    /// How the audit ran: a check that was skipped and why.
    public var notes: [String]
    /// The whole report as text, as the agent tool returns it.
    public var text: String

    public init(issues: [AccessibilityIssue], elementsChecked: Int, contrastChecked: Int = 0, notes: [String] = [], text: String = "") {
        self.issues = issues
        self.elementsChecked = elementsChecked
        self.contrastChecked = contrastChecked
        self.notes = notes
        self.text = text
    }

    public func count(_ severity: AccessibilitySeverity) -> Int {
        issues.count { $0.severity == severity }
    }
}

/// One element VoiceOver stops on, and what it says there.
public struct VoiceOverStop: Hashable, Sendable {
    public var role: String
    public var identifier: String?
    public var frame: CGRect
    public var label: String?
    public var value: String?
    /// As spoken: "Button", "Heading", "Selected", "Dimmed", ….
    public var traits: [String]
    public var hint: String?
    /// Everything VoiceOver says, in order.
    public var announcement: String
    public var isHeading: Bool
    /// Where VoiceOver's double tap lands.
    public var activationPoint: CGPoint

    public init(
        role: String, identifier: String? = nil, frame: CGRect, label: String?, value: String? = nil,
        traits: [String] = [], hint: String? = nil, announcement: String, isHeading: Bool = false,
        activationPoint: CGPoint? = nil
    ) {
        self.role = role
        self.identifier = identifier
        self.frame = frame
        self.label = label
        self.value = value
        self.traits = traits
        self.hint = hint
        self.announcement = announcement
        self.isHeading = isHeading
        self.activationPoint = activationPoint ?? CGPoint(x: frame.midX, y: frame.midY)
    }
}
