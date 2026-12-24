import Foundation
import TetherAgent
import TetherCore
import TetherHost

/// What agents and devices need the person for, on the standalone daemon.
///
/// Attached to a terminal (`tether serve`), the daemon shows the oldest request there and waits:
/// Return (or `done`) when the person has done it, `decline` when they will not. A paired page shows
/// the whole list and answers any of it. With neither, nobody is here: the server then shows an
/// agent's request in the terminal of the `tether` command that made the call, if a person is at it,
/// and otherwise fails the call saying nobody was here to take over.
///
/// A prompt Tether saw on a device is on the same list, though no agent waits for it. It goes when
/// the prompt does.
@MainActor
final class DaemonHandoff: AttendanceAwareHandoffProvider, PersonRequestList {
    private struct Item {
        let request: HandoffRequest
        let title: String
        /// The device's name, once it is known.
        var device: String?
        /// The agent that waits; nil for a prompt.
        let continuation: CheckedContinuation<HandoffOutcome?, Never>?
        var isShown = false
        var isEntering = false
    }

    typealias Unlock = @Sendable (TerminalUnlock.Action, DeviceID) async throws -> Bool
    private let unlock: Unlock?
    private var unlocking: Task<Bool, any Error>?
    private var interactive: Bool
    private var isStopped = false
    private var items: [Item] = []
    private let watch: RequestWatch?
    /// Waits for the last page to go while agents wait for one.
    private var pageLeaving: Task<Void, Never>?
    /// When the request on the terminal went away without an answer there.
    private var goneAt: ContinuousClock.Instant?
    /// How long a line typed after that may still have been meant for it.
    private let pause: Duration
    private let now: @Sendable () -> ContinuousClock.Instant
    private let output: DaemonOutput
    private let deviceName: @Sendable (DeviceID) async -> String?
    private nonisolated let changed = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)

    /// - Parameter watch: Says whether a paired page follows the list. Nil: none can.
    nonisolated init(
        interactive: Bool, output: DaemonOutput, unlock: Unlock? = nil,
        now: @escaping @Sendable () -> ContinuousClock.Instant = { .now },
        watch: RequestWatch? = nil, pause: Duration = .seconds(1),
        deviceName: @escaping @Sendable (DeviceID) async -> String? = { _ in nil }
    ) {
        self.unlock = unlock
        self.interactive = interactive
        self.output = output
        self.watch = watch
        self.pause = pause
        self.now = now
        self.deviceName = deviceName
    }

    // MARK: Agents

    private var isAttended: Bool { !isStopped && (interactive || watch?.isWatched == true) }

    func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        await requestUserIfAttended(request) ?? .cancelled
    }

    func requestUserIfAttended(_ request: HandoffRequest) async -> HandoffOutcome? {
        let device = if isAttended, let id = request.deviceID { await deviceName(id) } else { String?.none }
        guard isAttended else {
            report(request, outcome: "nobody_there")
            return nil
        }
        guard !Task.isCancelled else { return .cancelled }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                if !interactive { report(request, outcome: "asked_page") }
                add(Item(request: request, title: PersonRequestTitle.of(request), device: device, continuation: continuation))
                followPages()
            }
        } onCancel: {
            Task { await self.withdraw(request.id) }
        }
    }

    // MARK: The terminal

    /// Takes a line typed at the daemon's terminal when it answers a waiting request: an empty line
    /// or `done`, `decline`, or an explicit local unlock action on a named device that is locked or
    /// shows its passcode prompt.
    /// Other lines are left to the approvals.
    func answer(_ input: String) async -> Bool {
        guard interactive, let request = items.first?.request else { return false }
        let action = TerminalUnlock.Action(rawValue: input)
        if let goneAt, now() - goneAt < pause, action != nil || ["", "done", "decline"].contains(input) {
            output.emit("handoff", "The request before this one has gone, so nothing was answered. Type it again for the one shown now.")
            return true
        }
        if let action, let unlock, Self.takesPasscode(request), let id = request.deviceID {
            guard !isEntering(on: request) else {
                output.emit("handoff", "A passcode is being entered on this device already.")
                return true
            }
            let task = Task { try await unlock(action, id) }
            unlocking = task
            defer { unlocking = nil }
            do {
                // A prompt that took the passcode may have gone from the list by itself.
                if try await task.value { finish(request.id, with: .done, atTerminal: true) }
            } catch {
                if !task.isCancelled { output.emit("handoff", "Unlock unavailable. Check the device or unlock it manually.") }
            }
            return true
        }
        switch input {
        case "", "done": finish(request.id, with: .done, atTerminal: true)
        case "decline": finish(request.id, with: .declined, atTerminal: true)
        default: return false
        }
        return true
    }

    /// The terminal closed. Agents still waiting are left to a paired page, when one is there, or
    /// go to the caller's terminal, or fail.
    func close() {
        unlocking?.cancel()
        interactive = false
        if isAttended { followPages() } else { giveBack() }
    }

    /// The daemon stops: nobody is asked any more.
    func stop() {
        isStopped = true
        close()
        pageLeaving?.cancel()
        items.removeAll()
        changed.send(())
    }

    // MARK: Paired pages

    /// Without a terminal, agents wait only as long as a page is there.
    private func followPages() {
        guard !interactive, pageLeaving == nil, let watch, items.contains(where: { $0.continuation != nil }) else { return }
        pageLeaving = Task { [weak self] in
            guard (try? await watch.untilUnwatched()) != nil else { return }
            self?.pagesLeft()
        }
    }

    private func pagesLeft() {
        pageLeaving = nil
        // One came back at the last moment.
        if isAttended { followPages() } else { giveBack() }
    }

    /// Nobody is here to take over: the server asks elsewhere. Prompts stay for the next page.
    private func giveBack() {
        let waiting = items.filter { $0.continuation != nil }
        guard !waiting.isEmpty else { return }
        items.removeAll { $0.continuation != nil }
        for item in waiting {
            report(item.request, outcome: "nobody_there")
            item.continuation?.resume(returning: nil)
        }
        changed.send(())
    }

    // MARK: The list

    var openRequests: [OpenPersonRequest] {
        items.map {
            OpenPersonRequest(request: $0.request, title: $0.title, isWaiting: $0.continuation != nil, isEntering: $0.isEntering)
        }
    }

    nonisolated func changes() -> AsyncStream<Void> { changed.stream() }

    @discardableResult
    func raise(_ request: HandoffRequest, title: String) -> UUID {
        if !isStopped { add(Item(request: request, title: title, device: nil, continuation: nil)) }
        return request.id
    }

    func withdraw(_ id: UUID) { finish(id, with: .cancelled) }

    func answer(_ id: UUID, with outcome: HandoffOutcome) { finish(id, with: outcome) }

    func beginEntering(_ id: UUID) -> HandoffRequest? {
        guard let index = items.firstIndex(where: { $0.request.id == id }), !isEntering(on: items[index].request) else { return nil }
        items[index].isEntering = true
        changed.send(())
        return items[index].request
    }

    /// Whether the request is for the device's own passcode, on its lock screen or in its prompt.
    private static func takesPasscode(_ request: HandoffRequest) -> Bool { DeviceAutomation.action(for: request) != nil }

    /// Whether a passcode is being entered on the request's device, from a page or here. Two at once
    /// would mix their digits. For a prompt the terminal marks its request as the page does, once the
    /// code is typed.
    private func isEntering(on request: HandoffRequest) -> Bool {
        items.contains { $0.isEntering && ($0.request.id == request.id || $0.request.deviceID == request.deviceID) }
            || unlocking != nil && items.first?.request.reason == .deviceLocked && items.first?.request.deviceID == request.deviceID
    }

    func endEntering(_ id: UUID) {
        guard let index = items.firstIndex(where: { $0.request.id == id }) else { return }
        items[index].isEntering = false
        changed.send(())
    }

    private func add(_ item: Item) {
        items.append(item)
        showFirst()
        changed.send(())
    }

    private func finish(_ id: UUID, with outcome: HandoffOutcome, atTerminal: Bool = false) {
        guard let index = items.firstIndex(where: { $0.request.id == id }) else { return }
        // A prompt goes from the list as soon as it took the passcode, before that is saved.
        if index == 0, items[0].request.reason == .deviceLocked || !items[0].isEntering { unlocking?.cancel() }
        let item = items.remove(at: index)
        if item.isShown { goneAt = atTerminal ? nil : now() }
        if item.continuation != nil || item.isShown { report(item.request, outcome: outcome.rawValue, isPrompt: item.continuation == nil) }
        item.continuation?.resume(returning: outcome)
        showFirst()
        changed.send(())
    }

    // MARK: Words

    /// Shows the oldest request at the terminal, once.
    private func showFirst() {
        guard interactive, let first = items.first, !first.isShown else { return }
        // The watcher knows only the identifier of a device.
        if first.continuation == nil, first.device == nil, let id = first.request.deviceID {
            Task {
                let name = await deviceName(id) ?? id.rawValue
                guard let index = items.firstIndex(where: { $0.request.id == first.request.id }) else { return }
                items[index].device = name
                showFirst()
            }
            return
        }
        items[0].isShown = true
        show(first)
    }

    private func show(_ item: Item) {
        let request = item.request
        let target = (item.device ?? request.deviceID?.rawValue).map { " on \($0)" } ?? ""
        var fields = ["id": request.id.uuidString, "client": "", "message": request.message,
                      "device": request.deviceID?.rawValue ?? "", "choices": "done/decline"]
        let local = unlock != nil && Self.takesPasscode(request)
            ? "\nOn an iPhone or iPad with control, type enter for a hidden prompt, remember (or remember without touchid) to save the code too, touchid or unlock to use the saved code, or forget to remove it." : ""
        guard item.continuation != nil else {
            fields["title"] = item.title
            output.emit(
                "handoff", "\(item.title)\(target): \(request.message)\nThis goes away with the prompt. Press Return to put it aside now.\(local)",
                fields: fields
            )
            return
        }
        let client = request.client?.name ?? "An agent"
        fields["client"] = client
        output.emit(
            "handoff", "[\(client)] needs you\(target): \(request.message)\nPress Return when you are done, or type decline.\(local)",
            fields: fields
        )
    }

    private func report(_ request: HandoffRequest, outcome: String, isPrompt: Bool = false) {
        output.emit(
            "handoff", isPrompt ? "Device prompt: \(outcome == HandoffOutcome.cancelled.rawValue ? "gone" : outcome)" : "request_user: \(outcome)",
            fields: ["id": request.id.uuidString, "client": isPrompt ? "" : request.client?.name ?? "", "outcome": outcome]
        )
    }
}
