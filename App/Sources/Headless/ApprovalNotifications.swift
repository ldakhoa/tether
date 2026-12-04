import Foundation
import TetherCore

/// What one notification for an approval says, while Tether runs headless.
struct ApprovalNotification: Equatable, Sendable {
    static let category = "dev.tether.approval"
    /// The same, without "Allow for This Run": an action that erases data is asked every time.
    static let erasingCategory = "dev.tether.approval.erasing"

    let requestID: UUID
    let title: String
    let subtitle: String
    let body: String
    let erasesData: Bool

    /// "Claude Code asks", "iPhone 17 · open_url", and the question.
    static func of(_ request: ApprovalRequest, deviceName: String?) -> ApprovalNotification {
        let device = deviceName ?? request.deviceID?.rawValue
        return ApprovalNotification(
            requestID: request.id,
            title: "\(request.client.name) asks",
            subtitle: [device, request.tool].compactMap { $0 }.joined(separator: " · "),
            body: request.title,
            erasesData: request.erasesData
        )
    }
}

/// What the person chose on an approval notification.
enum ApprovalNotificationAction: String, Sendable, CaseIterable {
    case allow = "dev.tether.approval.allow"
    case allowForRun = "dev.tether.approval.allowForRun"
    case deny = "dev.tether.approval.deny"

    var title: String {
        switch self {
        case .allow: "Allow"
        case .allowForRun: "Allow for This Run"
        case .deny: "Deny"
        }
    }
}

/// The Mac's notification centre for approvals, as `tether headless` uses it. Tests use a fake:
/// they must never ask this Mac for permission or post a notification.
@MainActor
protocol ApprovalNotificationCenter: AnyObject {
    /// Set by the headless controller: what the person chose on an approval notification.
    var onApprovalResponse: ((_ requestID: UUID, _ action: ApprovalNotificationAction) -> Void)? { get set }
    /// Adds the approvals' buttons. Called once, when the headless run starts.
    func registerApprovalActions()
    func post(_ notification: ApprovalNotification) async
    func remove(_ requestIDs: [UUID])
}
