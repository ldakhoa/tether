import Foundation
import Observation
import TetherCore

/// Queues agent requests that need the user's consent. Each `decide` call suspends until the
/// user answers that request; the UI shows `current` and calls `resolve`.
@MainActor
@Observable
final class ApprovalCenter: ApprovalProvider {
    private struct Pending {
        let request: ApprovalRequest
        let continuation: CheckedContinuation<ApprovalDecision, Never>
    }

    private var queue: [Pending] = []

    /// Called whenever the request at the front of the queue changes.
    @ObservationIgnored var onCurrentChange: ((ApprovalRequest?) -> Void)?

    init() {}

    var current: ApprovalRequest? { queue.first?.request }
    var pendingCount: Int { queue.count }

    nonisolated func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        await withTaskCancellationHandler {
            await enqueue(request)
        } onCancel: {
            // The agent went away; nobody is waiting for an answer any more.
            Task { @MainActor in self.resolve(request.id, with: .deny) }
        }
    }

    func resolve(_ id: ApprovalRequest.ID, with decision: ApprovalDecision) {
        guard let index = queue.firstIndex(where: { $0.request.id == id }) else { return }
        let wasCurrent = index == 0
        let pending = queue.remove(at: index)
        pending.continuation.resume(returning: decision)
        if wasCurrent { onCurrentChange?(current) }
    }

    /// Answers the request on screen.
    func resolveCurrent(with decision: ApprovalDecision) {
        guard let current else { return }
        resolve(current.id, with: decision)
    }

    private func enqueue(_ request: ApprovalRequest) async -> ApprovalDecision {
        if Task.isCancelled { return .deny }
        return await withCheckedContinuation { continuation in
            queue.append(Pending(request: request, continuation: continuation))
            if queue.count == 1 { onCurrentChange?(request) }
        }
    }
}
