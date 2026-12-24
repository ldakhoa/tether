import Foundation
import Observation
import TetherCore
import TetherHost

/// Keeps what agents and the prompt watcher ask the person to do on a device (Face ID, a
/// passcode, signing in, a purchase), for several agents and devices at once. An agent's
/// `request_user` suspends in `requestUser` until the person answers in the banner, the menu bar
/// or a notification; a request whose task is cancelled (the agent went away) is dropped with
/// `.cancelled`. The prompt watcher raises requests nobody waits for (`raise`) and withdraws them
/// when the prompt goes away. Paired pages show and answer the same list (`BrowserRequests`).
@MainActor
@Observable
final class HandoffCenter: HandoffProvider, PersonRequestList {
    /// One request as the app shows it.
    struct Item: Identifiable, Hashable, Sendable {
        enum Origin: Hashable, Sendable {
            /// An agent called `request_user` and waits for the answer.
            case agent
            /// The prompt watcher saw a prompt that needs the person; nobody waits.
            case prompt
        }

        let request: HandoffRequest
        /// "Face ID needed", "Passcode needed", "Your turn".
        let title: String
        let origin: Origin

        var id: UUID { request.id }
        var deviceID: DeviceID? { request.deviceID }
    }

    /// Oldest first.
    private(set) var items: [Item] = []
    /// Requests whose passcode is being entered, here or from a paired page.
    private(set) var entering: Set<UUID> = []
    @ObservationIgnored private nonisolated let changed = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)
    @ObservationIgnored private var waiting: [UUID: CheckedContinuation<HandoffOutcome, Never>] = [:]

    /// Called after a request joins the list.
    @ObservationIgnored var onAdd: ((Item) -> Void)?
    /// Called after a request leaves the list, with how it ended.
    @ObservationIgnored var onRemove: ((Item, HandoffOutcome) -> Void)?

    init() {}

    var count: Int { items.count }

    func item(_ id: UUID) -> Item? {
        items.first { $0.id == id }
    }

    /// The requests for one device, oldest first.
    func items(for deviceID: DeviceID) -> [Item] {
        items.filter { $0.deviceID == deviceID }
    }

    /// Requests that name no device; the open window shows them.
    var unassigned: [Item] {
        items.filter { $0.deviceID == nil }
    }

    func hasRequest(for deviceID: DeviceID) -> Bool {
        items.contains { $0.deviceID == deviceID }
    }

    /// The request a device's sidebar row marks: its oldest, unless a window shows the device
    /// (its banner is on screen then).
    func badge(for deviceID: DeviceID, isShown: Bool) -> Item? {
        isShown ? nil : items.first { $0.deviceID == deviceID }
    }

    // MARK: Agents

    nonisolated func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        await withTaskCancellationHandler {
            await enqueue(request)
        } onCancel: {
            // The agent went away; nobody is waiting for an answer any more.
            Task { @MainActor in self.finish(request.id, with: .cancelled) }
        }
    }

    private func enqueue(_ request: HandoffRequest) async -> HandoffOutcome {
        // Cancelled before this ran: the handler may already have found nothing to drop. After
        // this check the request is queued at once, so a later handler finds it.
        if Task.isCancelled { return .cancelled }
        return await withCheckedContinuation { continuation in
            waiting[request.id] = continuation
            add(Item(request: request, title: HandoffTitle.of(request), origin: .agent))
        }
    }

    // MARK: Prompts

    /// Shows a request nobody waits for. Returns its id, for `withdraw`.
    @discardableResult
    func raise(_ request: HandoffRequest, title: String) -> UUID {
        add(Item(request: request, title: title, origin: .prompt))
        return request.id
    }

    /// Removes a request that ended on its own (the prompt went away).
    func withdraw(_ id: UUID) {
        finish(id, with: .cancelled)
    }

    // MARK: The person

    /// The person's answer: `.done` or `.declined`.
    func answer(_ id: UUID, with outcome: HandoffOutcome) {
        finish(id, with: outcome)
    }

    // MARK: Paired pages

    var openRequests: [OpenPersonRequest] {
        items.map {
            OpenPersonRequest(
                request: $0.request, title: $0.title, isWaiting: $0.origin == .agent, isEntering: entering.contains($0.id)
            )
        }
    }

    nonisolated func changes() -> AsyncStream<Void> { changed.stream() }

    func beginEntering(_ id: UUID) -> HandoffRequest? {
        // One passcode at a time on a device: two would mix their digits.
        guard let item = item(id), !entering.contains(where: { $0 == id || self.item($0)?.deviceID == item.deviceID }) else { return nil }
        entering.insert(id)
        changed.send(())
        return item.request
    }

    func endEntering(_ id: UUID) {
        guard entering.remove(id) != nil else { return }
        changed.send(())
    }

    private func add(_ item: Item) {
        items.append(item)
        onAdd?(item)
        changed.send(())
    }

    private func finish(_ id: UUID, with outcome: HandoffOutcome) {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return }
        let item = items.remove(at: index)
        entering.remove(id)
        waiting.removeValue(forKey: id)?.resume(returning: outcome)
        onRemove?(item, outcome)
        changed.send(())
    }
}

/// The short title a request shows.
enum HandoffTitle {
    static let yourTurn = PersonRequestTitle.yourTurn

    static func of(_ request: HandoffRequest) -> String { PersonRequestTitle.of(request) }

    /// The agent that asked; nil for a prompt the watcher saw, which nobody asked for.
    static func requester(of item: HandoffCenter.Item) -> String? {
        guard item.origin == .agent else { return nil }
        return item.request.client.map { "Asked by \($0.name)" } ?? "Asked by an agent"
    }

    /// `text` cut to `limit` characters at a word, for a menu item.
    static func abbreviated(_ text: String, limit: Int = 80) -> String {
        guard text.count > limit else { return text }
        let cut = text.prefix(limit)
        let word = cut.lastIndex(of: " ").map { cut[..<$0] } ?? cut
        return word.trimmingCharacters(in: .whitespacesAndNewlines.union(.punctuationCharacters)) + "…"
    }

    /// The symbol for a request's kind.
    static func systemImage(of item: HandoffCenter.Item) -> String {
        switch item.title {
        case "Face ID needed": "faceid"
        case "Touch ID needed": "touchid"
        case "Passcode needed", "Unlock needed": "lock.fill"
        case "Apple Account password needed": "person.crop.circle.badge.exclamationmark"
        case "Purchase needs you": "creditcard.fill"
        default: "hand.raised.fill"
        }
    }
}
