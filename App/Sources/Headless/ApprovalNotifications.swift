import Foundation
import TetherCore

/// What one notification for an approval says, while Tether runs headless.
struct ApprovalNotification: Equatable, Sendable {
    /// Allow, Allow for This Run, Deny: a request the session or the run may cover.
    static let category = "dev.tether.approval"
    /// Allow and Deny only: a request asked every time with nothing to stop, because it erases
    /// data or its agent did not say who it is.
    static let erasingCategory = "dev.tether.approval.erasing"
    /// Allow, Don't Ask Again, Deny: asked every time, and the person may stop being asked about
    /// this agent and action. There is no session action.
    static let stoppableCategory = "dev.tether.approval.stoppable"

    let requestID: UUID
    let title: String
    let subtitle: String
    let body: String
    let erasesData: Bool
    /// The request is asked every time (`ApprovalRequest.askedEveryTime`).
    let askedEveryTime: Bool
    /// "Don't Ask Again" can be offered (`ApprovalPolicy.canDontAskAgain`).
    let offersDontAskAgain: Bool

    /// The buttons' category: never a session action for a request asked every time.
    var categoryIdentifier: String {
        if offersDontAskAgain { return Self.stoppableCategory }
        return askedEveryTime ? Self.erasingCategory : Self.category
    }

    /// "Claude Code asks", "iPhone 17 · open_url", and the question.
    static func of(_ request: ApprovalRequest, deviceName: String?, offersDontAskAgain: Bool = false) -> ApprovalNotification {
        let device = deviceName ?? request.deviceID?.rawValue
        return ApprovalNotification(
            requestID: request.id,
            title: "\(request.client.name) asks",
            subtitle: [device, request.tool].compactMap { $0 }.joined(separator: " · "),
            body: request.title,
            erasesData: request.erasesData,
            askedEveryTime: request.askedEveryTime,
            offersDontAskAgain: offersDontAskAgain && request.canStopAsking
        )
    }
}

/// What the person chose on an approval notification.
enum ApprovalNotificationAction: String, Sendable, CaseIterable {
    case allow = "dev.tether.approval.allow"
    case allowForRun = "dev.tether.approval.allowForRun"
    case dontAskAgain = "dev.tether.approval.dontAskAgain"
    case deny = "dev.tether.approval.deny"

    var title: String {
        switch self {
        case .allow: "Allow"
        case .allowForRun: "Allow for This Run"
        case .dontAskAgain: "Don\u{2019}t Ask Again"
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
