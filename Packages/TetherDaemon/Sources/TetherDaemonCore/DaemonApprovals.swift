import Foundation
import TetherAgent
import TetherCore

/// Who answers an approval on the standalone daemon, in order:
///
/// 1. `--allow` (``DaemonApprovalPolicy``): a remembered tool by its name or `all`; a tool asked
///    every time only by its action key, and only if the person may stop being asked about it or
///    it is one of ``DaemonApprovalPolicy/allowedOnlyByName``; never a tool that erases data.
/// 2. The daemon's own terminal, when it runs attached to one (`tether serve`): `y`, `a` (this
///    tool for the rest of the run, not for a call asked every time) or `n` on its standard input.
/// 3. Otherwise nobody: the daemon says so (``AttendanceAwareApprovalProvider``) rather than
///    refusing, and the server asks the terminal of the `tether` command that made the call, if a
///    person is at it, or fails the call saying nobody was here (the command exits with code 7).

public struct DaemonApprovalPolicy: Sendable {
    /// No answer to these is remembered, neither here nor in the app, but naming one at launch
    /// permits unattended use: browser pairing and unlocking a device, as in the app's headless
    /// approval policy, and the commands of a fleet hold in its disposable emulator.
    static let allowedOnlyByName: Set<String> = ["start_browser_pairing", "manage_browser_clients", "run_in_guest", "unlock_device"]

    public var allowAll: Bool
    public var allowed: Set<String>

    public init(allowAll: Bool = false, allowed: Set<String> = []) {
        self.allowAll = allowAll
        self.allowed = allowed
    }

    /// The answer `--allow` gives ahead of time, if any.
    public func automaticDecision(for request: ApprovalRequest) -> ApprovalDecision? {
        guard !request.erasesData else { return nil }
        if request.askedEveryTime {
            let permitsExplicitAllow = request.canStopAsking || Self.allowedOnlyByName.contains(request.tool)
            return permitsExplicitAllow && allowed.contains(request.actionKey) ? .allowedEarlier : nil
        }
        if allowed.contains(request.tool) { return .allowedEarlier }
        return allowAll ? .allowedWithoutAsking : nil
    }
}

actor DaemonApprovals: AttendanceAwareApprovalProvider {
    private struct Pending {
        let request: ApprovalRequest
        /// Nil: nobody answered because the terminal closed.
        let continuation: CheckedContinuation<ApprovalDecision?, Never>
    }

    private var policy: DaemonApprovalPolicy
    private(set) var interactive: Bool
    private var pending: [Pending] = []
    private let output: DaemonOutput

    init(policy: DaemonApprovalPolicy, interactive: Bool, output: DaemonOutput) {
        self.policy = policy
        self.interactive = interactive
        self.output = output
    }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        await decideIfAttended(request) ?? .deny
    }

    /// Nil when nobody is at the daemon's terminal and `--allow` does not cover the request.
    func decideIfAttended(_ request: ApprovalRequest) async -> ApprovalDecision? {
        if let decision = policy.automaticDecision(for: request) {
            report(request, decision: decision)
            return decision
        }
        guard interactive else {
            reportNobody(request)
            return nil
        }
        guard !Task.isCancelled else { return .deny }

        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                pending.append(Pending(request: request, continuation: continuation))
                if pending.count == 1 { report(request) }
            }
        } onCancel: {
            Task { await self.cancel(request.id) }
        }
    }

    func answer(_ input: String) {
        guard let first = pending.first else { return }
        switch input {
        case "y": resolveFirst(.allowOnce)
        case "n": resolveFirst(.deny)
        case "a" where !first.request.askedEveryTime && !first.request.erasesData:
            policy.allowed.insert(first.request.tool)
            resolveFirst(.allowedEarlier)
        default: report(first.request)
        }
    }

    /// The terminal closed: questions still open go to the caller's terminal, or fail as unanswered.
    func close() {
        interactive = false
        for item in pending {
            reportNobody(item.request)
            item.continuation.resume(returning: nil)
        }
        pending.removeAll()
    }

    private func cancel(_ id: UUID) {
        guard let index = pending.firstIndex(where: { $0.request.id == id }) else { return }
        pending.remove(at: index).continuation.resume(returning: .deny)
        if index == 0, let next = pending.first { report(next.request) }
    }

    private func resolveFirst(_ decision: ApprovalDecision) {
        let first = pending.removeFirst()
        report(first.request, decision: decision)
        first.continuation.resume(returning: decision)
        while let next = pending.first {
            guard let automatic = policy.automaticDecision(for: next.request) else {
                report(next.request)
                break
            }
            pending.removeFirst()
            report(next.request, decision: automatic)
            next.continuation.resume(returning: automatic)
        }
    }

    private func reportNobody(_ request: ApprovalRequest) {
        output.emit(
            "approval", "\(request.tool) approval: nobody at this terminal; asking the caller's terminal if it has one",
            fields: ["id": request.id.uuidString, "tool": request.tool, "title": request.title,
                     "client": request.client.name, "decision": "nobody_to_ask"]
        )
    }

    private func report(_ request: ApprovalRequest, decision: ApprovalDecision? = nil) {
        var fields = ["id": request.id.uuidString, "tool": request.tool, "title": request.title, "client": request.client.name]
        let message: String
        if let decision {
            fields["decision"] = decision.rawValue
            message = "\(request.tool) approval: \(decision.rawValue)"
        } else {
            let choices = request.askedEveryTime || request.erasesData ? "y/n" : "y/a/n"
            // The caller chose parts of the question: nothing in it may pass for a line of Tether's.
            let detail = request.detail.map { "\n\($0.replacingOccurrences(of: "\n", with: "\n  "))" } ?? ""
            let client = DaemonOutput.printable(request.client.name, singleLine: true)
            let title = DaemonOutput.printable(request.title, singleLine: true)
            fields["choices"] = choices
            fields["detail"] = request.detail
            message = "[\(client)] \(title)\(detail) [\(choices)]"
        }
        output.emit("approval", message, fields: fields)
    }
}
