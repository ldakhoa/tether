import Foundation
import TetherCore

/// Presents an agent's `request_review` on the standalone daemon (`tether serve`).
///
/// While a paired browser is connected, the request stays open so the person can annotate or
/// approve the screen directly in the browser UI (which calls `save_review(request_id: ...)` and
/// cancels this wait). When `tether serve` is attached to an interactive terminal, the person can
/// also press Return (or type `approve` / `done`) to approve or type `decline`. When running
/// detached with no browser connected, returns `.nobodyThere` immediately.
actor DaemonReviewHost: ReviewHostProvider {
    private struct Pending {
        let request: ReviewRequest
        let continuation: CheckedContinuation<ReviewHostOutcome, Never>
    }

    private var interactive: Bool
    private var pending: [Pending] = []
    private let output: DaemonOutput
    private let hasBrowser: @Sendable () async -> Bool

    init(
        interactive: Bool,
        output: DaemonOutput,
        hasBrowser: @escaping @Sendable () async -> Bool
    ) {
        self.interactive = interactive
        self.output = output
        self.hasBrowser = hasBrowser
    }

    func requestReview(_ request: ReviewRequest) async -> ReviewHostOutcome {
        let browserConnected = await hasBrowser()
        guard interactive || browserConnected else {
            report(request, outcome: "nobody_there")
            return .nobodyThere
        }
        guard !Task.isCancelled else { return .cancelled }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                pending.append(Pending(request: request, continuation: continuation))
                if pending.count == 1 {
                    show(request, browserConnected: browserConnected)
                }
            }
        } onCancel: {
            Task { await self.cancel(request.id) }
        }
    }

    /// Handles a line typed at `tether serve`'s terminal for a pending review request.
    func answer(_ input: String) -> Bool {
        guard !pending.isEmpty else { return false }
        switch input {
        case "", "approve", "done":
            resolveFirst(.approved)
        case "decline":
            resolveFirst(.declined)
        default:
            return false
        }
        return true
    }

    /// Stops waiting for any pending review requests when the daemon shuts down.
    func close() {
        interactive = false
        for item in pending {
            item.continuation.resume(returning: .cancelled)
        }
        pending.removeAll()
    }

    private func cancel(_ id: String) {
        guard let index = pending.firstIndex(where: { $0.request.id == id }) else { return }
        let item = pending.remove(at: index)
        item.continuation.resume(returning: .cancelled)
        if index == 0, let next = pending.first {
            Task {
                let connected = await self.hasBrowser()
                self.show(next.request, browserConnected: connected)
            }
        }
    }

    private func resolveFirst(_ outcome: ReviewHostOutcome) {
        let first = pending.removeFirst()
        report(first.request, outcome: outcome == .approved ? "approved" : "declined")
        first.continuation.resume(returning: outcome)
        if let next = pending.first {
            Task {
                let connected = await self.hasBrowser()
                self.show(next.request, browserConnected: connected)
            }
        }
    }

    private func show(_ request: ReviewRequest, browserConnected: Bool) {
        let client = request.client?.name ?? "An agent"
        let hint: String = switch (browserConnected, interactive) {
        case (true, true):
            "Review in your paired browser, or press Return to approve / type decline."
        case (true, false):
            "Waiting for review in the paired browser."
        case (false, true):
            "Press Return to approve, or type decline."
        case (false, false):
            ""
        }
        output.emit(
            "review",
            "[\(client)] asked for a review on \(request.deviceName): \(request.message)\n\(hint)",
            fields: [
                "id": request.id,
                "client": client,
                "device": request.deviceID.rawValue,
                "message": request.message,
                "choices": "approve/decline",
            ]
        )
    }

    private func report(_ request: ReviewRequest, outcome: String) {
        output.emit(
            "review",
            "request_review: \(outcome)",
            fields: [
                "id": request.id,
                "client": request.client?.name ?? "",
                "device": request.deviceID.rawValue,
                "outcome": outcome,
            ]
        )
    }
}
