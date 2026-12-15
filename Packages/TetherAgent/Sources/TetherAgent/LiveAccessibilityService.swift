import CoreGraphics
import Foundation
import TetherCore
internal import TetherCoreFFI

/// The Accessibility tab's audit and VoiceOver navigator, run by Tether's Rust core: the same
/// checks as the `accessibility_audit` agent tool, so the tab and an agent report the same
/// findings for the same screen.
public final class LiveAccessibilityService: AccessibilityService {
    public let elementAction: ElementActionHandler?

    public init(server: TetherAgentServer? = nil) {
        guard let server else {
            elementAction = nil
            return
        }
        elementAction = { deviceID, action in
            let request = try action.request()
            let output = try await server.callRemoteTool(
                clientID: "tether.inspector", clientName: "Tether Inspector", deviceID: deviceID.rawValue,
                tool: request.tool, argumentsJSON: request.arguments, timeout: .seconds(45)
            )
            guard !output.isError else { throw DeviceError.operationFailed(output.text) }
            return output.text
        }
    }

    public func audit(_ session: any DeviceSession, options: AccessibilityAuditOptions) async throws -> AccessibilityAuditReport {
        let report = try await calling {
            try await accessibilityAudit(
                session: SessionAdapter(session),
                options: FfiAuditOptions(contrast: options.contrast, largestText: options.largestText)
            )
        }
        return AccessibilityAuditReport(
            issues: report.issues.map(AccessibilityIssue.init),
            elementsChecked: Int(report.elementsChecked),
            contrastChecked: Int(report.contrastChecked),
            notes: report.notes,
            text: report.text
        )
    }

    public func voiceOverStops(_ session: any DeviceSession) async throws -> [VoiceOverStop] {
        try await calling { try await voiceoverStops(session: SessionAdapter(session)) }.map(VoiceOverStop.init)
    }

    public func activate(_ session: any DeviceSession, at point: CGPoint) async throws {
        try await calling {
            try await voiceoverActivate(session: SessionAdapter(session), point: FfiPoint(x: point.x, y: point.y))
        }
    }

    /// Turns the core's errors into the ones the rest of the app shows. The core's messages are
    /// whole sentences, so both kinds become `operationFailed`, which shows them as they are.
    private func calling<T>(_ body: () async throws -> T) async throws -> T {
        do {
            return try await body()
        } catch let error as FfiAccessibilityError {
            switch error {
            case .Unsupported(let message), .Failed(let message): throw DeviceError.operationFailed(message)
            case .Cancelled: throw CancellationError()
            }
        }
    }
}

extension AccessibilityIssue {
    fileprivate init(_ issue: FfiAuditIssue) {
        let severity: AccessibilitySeverity =
            switch issue.severity {
            case .error: .error
            case .warning: .warning
            case .notice: .notice
            }
        self.init(
            id: issue.id, check: issue.check, severity: severity,
            elements: issue.elements.map {
                AccessibilityAuditElement(role: $0.role, label: $0.label, identifier: $0.identifier, frame: CGRect($0.frame))
            },
            title: issue.title, why: issue.why, fix: issue.fix, detail: issue.detail, isEstimate: issue.estimated
        )
    }
}

extension VoiceOverStop {
    fileprivate init(_ stop: FfiVoiceOverStop) {
        self.init(
            role: stop.role, identifier: stop.identifier, frame: CGRect(stop.frame), label: stop.label, value: stop.value,
            traits: stop.traits, hint: stop.hint, announcement: stop.announcement, isHeading: stop.isHeading,
            activationPoint: CGPoint(x: stop.activationPoint.x, y: stop.activationPoint.y)
        )
    }
}

extension CGRect {
    fileprivate init(_ rect: FfiRect) {
        self.init(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }
}
