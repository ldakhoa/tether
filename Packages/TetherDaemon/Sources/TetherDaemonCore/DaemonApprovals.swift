import Foundation
import TetherCore

public struct DaemonApprovalPolicy: Sendable {
    public var allowAll: Bool
    public var allowed: Set<String>

    public init(allowAll: Bool = false, allowed: Set<String> = []) {
        self.allowAll = allowAll
        self.allowed = allowed
    }

    public func automaticDecision(for request: ApprovalRequest) -> ApprovalDecision? {
        guard !request.erasesData else { return nil }
        if request.askedEveryTime {
            // Pairing cannot be remembered through the terminal, but explicitly naming it at
            // launch permits unattended use, as in the app's headless approval policy.
            let permitsExplicitAllow = request.canStopAsking || request.tool == "start_browser_pairing"
            return permitsExplicitAllow && allowed.contains(request.actionKey) ? .allowedEarlier : nil
        }
        if allowed.contains(request.tool) { return .allowedEarlier }
        return allowAll ? .allowedWithoutAsking : nil
    }
}

actor DaemonApprovals: ApprovalProvider {
    private struct Pending {
        let request: ApprovalRequest
        let continuation: CheckedContinuation<ApprovalDecision, Never>
    }

    private var policy: DaemonApprovalPolicy
    private var interactive: Bool
    private var pending: [Pending] = []
    private let output: DaemonOutput

    init(policy: DaemonApprovalPolicy, interactive: Bool, output: DaemonOutput) {
        self.policy = policy
        self.interactive = interactive
        self.output = output
    }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        if let decision = policy.automaticDecision(for: request) {
            report(request, decision: decision)
            return decision
        }
        guard interactive, !Task.isCancelled else {
            report(request, decision: .deny)
            return .deny
        }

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

    func close() {
        interactive = false
        for item in pending { item.continuation.resume(returning: .deny) }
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

    private func report(_ request: ApprovalRequest, decision: ApprovalDecision? = nil) {
        var fields = ["id": request.id.uuidString, "tool": request.tool, "title": request.title, "client": request.client.name]
        let message: String
        if let decision {
            fields["decision"] = decision.rawValue
            message = "\(request.tool) approval: \(decision.rawValue)"
        } else {
            let choices = request.askedEveryTime || request.erasesData ? "y/n" : "y/a/n"
            let detail = request.detail.map { "\n\($0)" } ?? ""
            fields["choices"] = choices
            fields["detail"] = request.detail
            message = "[\(request.client.name)] \(request.title)\(detail) [\(choices)]"
        }
        output.emit("approval", message, fields: fields)
    }
}
