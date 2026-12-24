import Foundation
import TetherAgent
import TetherCore

/// `request_user` on the standalone daemon. Attached to a terminal (`tether serve`), the daemon
/// shows the request there and waits: Return (or `done`) when the person has done it, `decline`
/// when they will not. Detached, or once its terminal has closed, nobody is here: the server then
/// shows the request in the terminal of the `tether` command that made the call, if a person is at
/// it, and otherwise fails the call saying nobody was here to take over.
actor DaemonHandoff: AttendanceAwareHandoffProvider {
    private struct Pending {
        let request: HandoffRequest
        let continuation: CheckedContinuation<HandoffOutcome?, Never>
    }

    typealias Unlock = @Sendable (TerminalUnlock.Action, DeviceID) async throws -> Bool
    private let unlock: Unlock?
    private var entering: Task<Bool, any Error>?
    private var interactive: Bool
    private var pending: [Pending] = []
    private let output: DaemonOutput
    private let deviceName: @Sendable (DeviceID) async -> String?

    init(
        interactive: Bool, output: DaemonOutput, unlock: Unlock? = nil,
        deviceName: @escaping @Sendable (DeviceID) async -> String? = { _ in nil }
    ) {
        self.unlock = unlock
        self.interactive = interactive
        self.output = output
        self.deviceName = deviceName
    }

    func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        await requestUserIfAttended(request) ?? .cancelled
    }

    func requestUserIfAttended(_ request: HandoffRequest) async -> HandoffOutcome? {
        guard interactive else {
            report(request, outcome: "nobody_there")
            return nil
        }
        guard !Task.isCancelled else { return .cancelled }
        let device = if let id = request.deviceID { await deviceName(id) } else { String?.none }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                pending.append(Pending(request: request, continuation: continuation))
                if pending.count == 1 { show(request, device: device) }
            }
        } onCancel: {
            Task { await self.cancel(request.id) }
        }
    }

    /// Takes a line typed at the daemon's terminal when it answers a waiting request: an empty line
    /// or `done`, `decline`, or an explicit local unlock action on a named lock request.
    /// Other lines are left to the approvals.
    func answer(_ input: String) async -> Bool {
        guard let request = pending.first?.request else { return false }
        if let action = TerminalUnlock.Action(rawValue: input), let unlock,
           request.reason == .deviceLocked, let id = request.deviceID {
            let task = Task { try await unlock(action, id) }
            entering = task
            defer { entering = nil }
            do {
                let done = try await task.value
                if done, pending.first?.request.id == request.id { resolveFirst(.done) }
            } catch {
                if !task.isCancelled { output.emit("handoff", "Unlock unavailable. Check the device or unlock it manually.") }
            }
            return true
        }
        switch input {
        case "", "done": resolveFirst(.done)
        case "decline": resolveFirst(.declined)
        default: return false
        }
        return true
    }

    /// The terminal closed: requests still waiting go to the caller's terminal, or fail.
    func close() {
        entering?.cancel()
        interactive = false
        for item in pending { item.continuation.resume(returning: nil) }
        pending.removeAll()
    }

    private func cancel(_ id: UUID) {
        guard let index = pending.firstIndex(where: { $0.request.id == id }) else { return }
        if index == 0 { entering?.cancel() }
        let item = pending.remove(at: index)
        report(item.request, outcome: "cancelled")
        item.continuation.resume(returning: .cancelled)
        if index == 0, let next = pending.first { show(next.request, device: nil) }
    }

    private func resolveFirst(_ outcome: HandoffOutcome) {
        let first = pending.removeFirst()
        report(first.request, outcome: outcome == .done ? "done" : "declined")
        first.continuation.resume(returning: outcome)
        if let next = pending.first { show(next.request, device: nil) }
    }

    private func show(_ request: HandoffRequest, device: String?) {
        let client = request.client?.name ?? "An agent"
        let target = (device ?? request.deviceID?.rawValue).map { " on \($0)" } ?? ""
        let local = unlock != nil && request.reason == .deviceLocked && request.deviceID != nil
            ? "\nOn a locked iPhone or iPad with control, type remember for hidden entry (or remember without touchid), touchid or unlock to use the saved code, or forget to remove it." : ""
        output.emit(
            "handoff", "[\(client)] needs you\(target): \(request.message)\nPress Return when you are done, or type decline.\(local)",
            fields: ["id": request.id.uuidString, "client": client, "message": request.message,
                     "device": request.deviceID?.rawValue ?? "", "choices": "done/decline"]
        )
    }

    private func report(_ request: HandoffRequest, outcome: String) {
        output.emit(
            "handoff", "request_user: \(outcome)",
            fields: ["id": request.id.uuidString, "client": request.client?.name ?? "", "outcome": outcome]
        )
    }
}
