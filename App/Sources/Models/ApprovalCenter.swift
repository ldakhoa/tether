import Foundation
import Observation
import TetherCore

/// Queues agent requests that need the user's consent. Each `decide` call suspends until the
/// user answers that request; the UI shows `current` and calls `resolve`.
///
/// A request the person already decided about is answered at once and never queued: they allowed
/// that agent and action "Always", or turned off "Ask Before Risky Actions" (`ApprovalPolicy`).
/// An action that erases data is always queued, and so is one the core marks as asked every time
/// (`ApprovalRequest.askedEveryTime`) unless the person ticked "Don't ask again" for that agent
/// and action earlier (`ApprovalPolicy`).
@MainActor
@Observable
final class ApprovalCenter: ApprovalProvider {
    private struct Pending {
        let request: ApprovalRequest
        let continuation: CheckedContinuation<ApprovalDecision, Never>
    }

    private var queue: [Pending] = []

    /// How a request left the queue.
    enum Ending: Equatable, Sendable {
        case answered(ApprovalDecision)
        /// The agent went away before anyone answered.
        case withdrawn
    }

    /// Called whenever the request at the front of the queue changes.
    @ObservationIgnored var onCurrentChange: ((ApprovalRequest?) -> Void)?
    /// Called when a request joins the queue to wait for the person (not when one is answered
    /// ahead of time).
    @ObservationIgnored var onRequestQueued: ((ApprovalRequest) -> Void)?
    /// Called after a request left the queue, however it ended.
    @ObservationIgnored var onRemove: ((ApprovalRequest, Ending) -> Void)?

    /// What the person decided ahead of time.
    let policy: ApprovalPolicy

    init(policy: ApprovalPolicy = ApprovalPolicy()) {
        self.policy = policy
        policy.onChange = { [weak self] in self?.answerWaitingRequests() }
    }

    /// The person changed what is decided ahead of time (the switch went off, or they chose
    /// "Always"): requests already waiting that this now answers are answered, not left on screen.
    private func answerWaitingRequests() {
        for pending in queue {
            guard let answer = policy.automaticAnswer(for: pending.request) else { continue }
            resolve(pending.request.id, with: answer)
        }
    }

    var current: ApprovalRequest? { queue.first?.request }
    /// Every request waiting for the person, oldest first.
    var requests: [ApprovalRequest] { queue.map(\.request) }
    var pendingCount: Int { queue.count }

    nonisolated func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        await withTaskCancellationHandler {
            await enqueue(request)
        } onCancel: {
            // The agent went away; nobody is waiting for an answer any more.
            Task { @MainActor in self.finish(request.id, with: .deny, ending: .withdrawn) }
        }
    }

    /// Answers the request. `dontAskAgain` is the "Don't ask again" box: with Allow Once it saves
    /// the agent and action to the always-allowed list (when the request can be stopped and the
    /// agent said who it is), and the decision given is then `.allowAlways`. Deny never saves.
    func resolve(_ id: ApprovalRequest.ID, with decision: ApprovalDecision, dontAskAgain: Bool = false) {
        var decision = decision
        if dontAskAgain, decision == .allowOnce,
           let request = queue.first(where: { $0.request.id == id })?.request,
           policy.canDontAskAgain(request) {
            decision = .allowAlways
        }
        finish(id, with: decision, ending: nil)
    }

    /// Allows the request, and its tool for the rest of this run (`tether headless`'s `a`): other
    /// waiting requests for the tool are answered too. An action that erases data is allowed
    /// this once only. Any other request asked every time (one the person may stop being asked
    /// about, or one never saved, such as opening browser pairing) is not answered at all: it has
    /// no `a`, and nil comes back. Returns the decision given.
    @discardableResult
    func allowForThisRun(_ id: ApprovalRequest.ID) -> ApprovalDecision? {
        guard let request = queue.first(where: { $0.request.id == id })?.request else { return nil }
        if request.askedEveryTime, !request.erasesData { return nil }
        let decision: ApprovalDecision = request.erasesData ? .allowOnce : .allowForSession
        resolve(id, with: decision)
        policy.allowForThisRun(request)
        return decision
    }

    /// Allows the request once and saves "Don't ask again" for its agent and action
    /// (`tether headless`'s `d`, and the notification's button). Nothing happens, and nil comes
    /// back, when the request cannot be stopped or its agent did not say who it is. Returns the
    /// decision given.
    @discardableResult
    func dontAskAgain(_ id: ApprovalRequest.ID) -> ApprovalDecision? {
        guard let request = queue.first(where: { $0.request.id == id })?.request,
              policy.canDontAskAgain(request)
        else { return nil }
        resolve(id, with: .allowOnce, dontAskAgain: true)
        return .allowAlways
    }

    private func finish(_ id: ApprovalRequest.ID, with decision: ApprovalDecision, ending: Ending?) {
        guard let index = queue.firstIndex(where: { $0.request.id == id }) else { return }
        let wasCurrent = index == 0
        let pending = queue.remove(at: index)
        var decision = decision
        if decision == .allowAlways, !policy.alwaysAllow(pending.request) {
            // Never remembered for an action that erases data (or an agent that has not said who
            // it is): this one time is all the person allowed.
            decision = .allowOnce
        }
        if decision == .allowForSession, pending.request.askedEveryTime {
            // The session never covers a request asked every time.
            decision = .allowOnce
        }
        pending.continuation.resume(returning: decision)
        if wasCurrent { onCurrentChange?(current) }
        onRemove?(pending.request, ending ?? .answered(decision))
    }

    /// Answers the request on screen.
    func resolveCurrent(with decision: ApprovalDecision, dontAskAgain: Bool = false) {
        guard let current else { return }
        resolve(current.id, with: decision, dontAskAgain: dontAskAgain)
    }

    private func enqueue(_ request: ApprovalRequest) async -> ApprovalDecision {
        if Task.isCancelled { return .deny }
        if let answer = policy.automaticAnswer(for: request) { return answer }
        return await withCheckedContinuation { continuation in
            queue.append(Pending(request: request, continuation: continuation))
            if queue.count == 1 { onCurrentChange?(request) }
            onRequestQueued?(request)
        }
    }
}
