import Foundation
import Synchronization
import TetherCore

/// Answers approval requests from a script, one answer per request in order; the last answer
/// repeats. `.wait` never answers: the request stays open until the server withdraws it
/// (cancels the task), which `withdrawnCount` counts.
public final class ScriptedApprovals: ApprovalProvider {
    public enum Answer: Hashable, Sendable {
        case decide(ApprovalDecision)
        case wait
    }

    private struct State {
        var script: [Answer]
        var requests: [ApprovalRequest] = []
        var withdrawn = 0
    }

    private let state: Mutex<State>

    public init(_ script: [Answer]) {
        state = Mutex(State(script: script.isEmpty ? [.decide(.deny)] : script))
    }

    public convenience init(_ decisions: ApprovalDecision...) {
        self.init(decisions.map(Answer.decide))
    }

    /// Every request asked so far.
    public var requests: [ApprovalRequest] { state.withLock { $0.requests } }
    /// Requests the server withdrew before they were answered.
    public var withdrawnCount: Int { state.withLock { $0.withdrawn } }

    public func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        let answer = state.withLock { state in
            state.requests.append(request)
            return state.script.count > 1 ? state.script.removeFirst() : state.script[0]
        }
        switch answer {
        case .decide(let decision):
            return decision
        case .wait:
            await waitUntilCancelled()
            state.withLock { $0.withdrawn += 1 }
            return .deny
        }
    }
}

/// Answers handoff requests from a script, like `ScriptedApprovals`.
public final class ScriptedHandoff: HandoffProvider {
    public enum Answer: Hashable, Sendable {
        case outcome(HandoffOutcome)
        case wait
    }

    private struct State {
        var script: [Answer]
        var requests: [HandoffRequest] = []
        var withdrawn = 0
    }

    private let state: Mutex<State>

    public init(_ script: [Answer]) {
        state = Mutex(State(script: script.isEmpty ? [.outcome(.done)] : script))
    }

    public convenience init(_ outcomes: HandoffOutcome...) {
        self.init(outcomes.map(Answer.outcome))
    }

    public var requests: [HandoffRequest] { state.withLock { $0.requests } }
    public var withdrawnCount: Int { state.withLock { $0.withdrawn } }

    public func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        let answer = state.withLock { state in
            state.requests.append(request)
            return state.script.count > 1 ? state.script.removeFirst() : state.script[0]
        }
        switch answer {
        case .outcome(let outcome):
            return outcome
        case .wait:
            await waitUntilCancelled()
            state.withLock { $0.withdrawn += 1 }
            return .cancelled
        }
    }
}

private func waitUntilCancelled() async {
    while !Task.isCancelled {
        try? await Task.sleep(for: .seconds(3600))
    }
}
