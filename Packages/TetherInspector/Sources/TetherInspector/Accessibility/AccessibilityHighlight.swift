import CoreGraphics
import Foundation
import TetherCore

extension AccessibilitySeverity {
    public var title: String {
        switch self {
        case .error: "Errors"
        case .warning: "Warnings"
        case .notice: "Notices"
        }
    }

    public var systemImage: String {
        switch self {
        case .error: "xmark.octagon.fill"
        case .warning: "exclamationmark.triangle.fill"
        case .notice: "info.circle.fill"
        }
    }
}

/// A rectangle the tab wants outlined on the canvas, in upright display points.
public struct AccessibilityHighlight: Hashable, Sendable, Identifiable {
    public enum Kind: Hashable, Sendable {
        case issue(AccessibilitySeverity)
        case voiceOver
    }

    public var id: String
    public var frame: CGRect
    public var label: String
    public var kind: Kind

    public init(id: String, frame: CGRect, label: String, kind: Kind) {
        self.id = id
        self.frame = frame
        self.label = label
        self.kind = kind
    }
}

/// Reads an announcement aloud.
@MainActor
public protocol AnnouncementSpeaker: AnyObject {
    func speak(_ text: String)
    func stop()
}
