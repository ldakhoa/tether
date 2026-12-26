import CoreFoundation
import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost

/// Notes whether a paired page follows the list of requests, which it does with one long `wait`
/// after another. A host with nobody at its terminal can then leave a request to the page.
public final class RequestWatch: Sendable {
    private struct State {
        var waits = 0
        var lastEnded: ContinuousClock.Instant?
    }

    /// How long after its last `wait` a page still counts: it may be reloading, or connecting again.
    private let grace: Duration
    private let state = Mutex(State())

    public init(grace: Duration = .seconds(40)) {
        self.grace = grace
    }

    /// How long a page counts from now on without another `wait`. Nil when none does.
    private var left: Duration? {
        state.withLock { state in
            if state.waits > 0 { return grace }
            guard let lastEnded = state.lastEnded else { return nil }
            let left = grace - (ContinuousClock.now - lastEnded)
            return left > .zero ? left : nil
        }
    }

    /// Whether a page waits, or did so a moment ago.
    public var isWatched: Bool { left != nil }

    /// Returns once no page has watched for a while. Throws when cancelled.
    public func untilUnwatched() async throws {
        while let left { try await Task.sleep(for: left) }
    }

    func begin() { state.withLock { $0.waits += 1 } }

    func end() {
        state.withLock {
            $0.waits -= 1
            $0.lastEnded = .now
        }
    }
}

/// What the devices need the person for, on a paired page: the list as it changes, an answer to a
/// request, and a passcode for one that Tether can type.
///
/// A code typed on the page is sent to the device once and appears in no message, record or error
/// here; the page never gets a saved one.
public final class BrowserRequests: Sendable {
    static let name = RemoteToolLimits.personRequests
    static let savedNotAllowed = "This browser may not use the passcode saved on this Mac. Enter it once with Remember passcode on."

    private struct Listing: Sendable {
        let revision: String
        let rows: [Row]
    }

    private struct Latest {
        var rows: [Row] = []
        // Not from zero: a page that stays open while its host restarts keeps the old revision.
        var number = UInt64(Date.now.timeIntervalSince1970 * 1000)
    }

    private let requests: any PersonRequests
    private let access: SavedPasscodeAccess
    private let watch: RequestWatch
    private let longestWait: Duration
    /// By browser: they may not all use the saved passcodes.
    private let latest = Mutex<[String: Latest]>([:])

    /// - Parameters:
    ///   - access: The browsers that may use a passcode saved without Touch ID.
    ///   - watch: Shared with a host that wants to know whether a page is there.
    public convenience init(
        _ requests: any PersonRequests, access: SavedPasscodeAccess = SavedPasscodeAccess(), watch: RequestWatch = RequestWatch()
    ) {
        self.init(requests, access: access, watch: watch, longestWait: .seconds(25))
    }

    init(_ requests: any PersonRequests, access: SavedPasscodeAccess, watch: RequestWatch, longestWait: Duration) {
        self.requests = requests
        self.access = access
        self.watch = watch
        self.longestWait = longestWait
    }

    /// Whether a page has waited for the list a moment ago.
    public var isWatched: Bool { watch.isWatched }

    var tool: RemoteTool { RemoteTool(name: Self.name, title: "Device Requests") }

    // MARK: What the page asks for

    /// Read by hand, so that a refusal never repeats an argument.
    enum Action: Equatable {
        case wait(seen: String?)
        case answer(UUID, HandoffOutcome)
        case enter(UUID, Passcode, remembering: Bool)
        case saved(UUID)

        static let longestCode = Passcode.longestOnLockScreen

        init?(json: String) {
            guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  let name = object["action"] as? String else { return nil }
            let extra = Set(object.keys).subtracting(["action"])
            if name == "wait" {
                guard extra.isSubset(of: ["seen"]) else { return nil }
                guard let seen = object["seen"] else { self = .wait(seen: nil); return }
                guard let seen = seen as? String, seen.utf8.count <= 64 else { return nil }
                self = .wait(seen: seen)
                return
            }
            guard let id = (object["id"] as? String).flatMap(UUID.init(uuidString:)) else { return nil }
            switch name {
            case "answer" where extra == ["id", "answer"]:
                switch object["answer"] as? String {
                case "done": self = .answer(id, .done)
                case "declined": self = .answer(id, .declined)
                default: return nil
                }
            case "enter" where extra.isSubset(of: ["id", "code", "remember"]):
                guard let text = object["code"] as? String, text.count <= Self.longestCode,
                      text.utf8.count <= Self.longestCode * 4, let code = Passcode(text),
                      let remembering = Self.flag(object["remember"]) else { return nil }
                self = .enter(id, code, remembering: remembering)
            case "saved" where extra == ["id"]: self = .saved(id)
            default: return nil
            }
        }

        /// False when it is left out, nil when it is no `true` or `false`.
        private static func flag(_ value: Any?) -> Bool? {
            guard let value else { return false }
            // A number also reads as a Bool.
            guard let value = value as? NSNumber, CFGetTypeID(value) == CFBooleanGetTypeID() else { return nil }
            return value.boolValue
        }
    }

    // MARK: Replies

    private enum Result: String, Encodable {
        case accepted
        case acceptedNotSaved = "accepted_not_saved"
    }

    private struct Reply: Encodable {
        let listing: Listing
        let result: Result?

        private enum Key: String, CodingKey { case revision, requests, result }

        func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: Key.self)
            try container.encode(listing.revision, forKey: .revision)
            try container.encode(listing.rows, forKey: .requests)
            try container.encodeIfPresent(result, forKey: .result)
        }
    }

    /// A request as one browser sees it.
    private struct Row: Equatable, Encodable, Sendable {
        let request: PersonRequest
        /// Whether the browser may use a passcode saved without Touch ID.
        let isSavedAllowed: Bool

        private enum Key: String, CodingKey {
            case id, device, kind, title, message, waiting, passcode, working
            case deviceName = "device_name"
            case askedBy = "asked_by"
        }
        private enum OfferKey: String, CodingKey {
            case saved
            case canRemember = "can_remember"
        }

        func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: Key.self)
            try container.encode(request.id.uuidString, forKey: .id)
            // Null, not left out, for what the request does not have.
            try container.encode(request.deviceID?.rawValue, forKey: .device)
            try container.encode(request.deviceName, forKey: .deviceName)
            try container.encode(request.kind.rawValue, forKey: .kind)
            try container.encode(request.title, forKey: .title)
            try container.encode(request.message, forKey: .message)
            try container.encode(request.askedBy, forKey: .askedBy)
            try container.encode(request.isWaiting, forKey: .waiting)
            try container.encode(request.isWorking, forKey: .working)
            if let offer = request.passcode {
                var passcode = container.nestedContainer(keyedBy: OfferKey.self, forKey: .passcode)
                try passcode.encode(offer.canRemember, forKey: .canRemember)
                let saved = switch offer.saved {
                case .none: "none"
                case .withoutTouchID: isSavedAllowed ? "available" : "not_allowed"
                case .touchID: "touch_id"
                }
                try passcode.encode(saved, forKey: .saved)
            } else {
                try container.encodeNil(forKey: .passcode)
            }
        }
    }

    private static func output(_ listing: Listing, result: Result? = nil) throws -> RemoteToolOutput {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        return RemoteToolOutput(text: String(decoding: try encoder.encode(Reply(listing: listing, result: result)), as: UTF8.self))
    }

    /// The list now, for this browser. Its revision changes when anything in it does.
    private func list(for browser: String) async -> Listing {
        let rows = await requests.open().map { request in
            Row(request: request, isSavedAllowed: request.deviceID.map { access.allows(browser, on: $0) } ?? false)
        }
        return latest.withLock { all in
            var latest = all[browser] ?? Latest()
            if rows != latest.rows {
                latest.rows = rows
                latest.number += 1
            }
            all[browser] = latest
            return Listing(revision: String(latest.number), rows: rows)
        }
    }

    // MARK: Calls

    func run(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard call.deviceID.isEmpty, let action = Action(json: call.argumentsJSON) else {
            throw RemoteToolRefusal("The request is not valid.")
        }
        try Task.checkCancellation()
        switch action {
        case .wait(let seen):
            return try Self.output(await wait(seen: seen, for: call.clientID))
        case .answer(let id, let outcome):
            _ = try await openRequest(id)
            await requests.answer(id, with: outcome)
            return try Self.output(await list(for: call.clientID))
        case .enter(let id, let code, let remembering):
            let (request, offer) = try await offer(for: id)
            guard !remembering || offer.canRemember else {
                throw RemoteToolRefusal("This Mac can’t save the passcode, so nothing was sent.")
            }
            let outcome = await requests.enterPasscode(code, for: id, remembering: remembering)
            if remembering, outcome == .done, let device = request.deviceID { access.grant(call.clientID, on: device) }
            return try await report(outcome, for: call.clientID)
        case .saved(let id):
            let (request, offer) = try await offer(for: id)
            let isAllowed: @Sendable () -> Bool = { [access] in
                request.deviceID.map { access.allows(call.clientID, on: $0) } ?? false
            }
            switch offer.saved {
            case .none: throw RemoteToolRefusal("No passcode is saved for this device.")
            case .withoutTouchID where !isAllowed(): throw RemoteToolRefusal(Self.savedNotAllowed)
            case .withoutTouchID, .touchID:
                let outcome = await requests.useSavedPasscode(for: id, by: call.clientName, allowingWithoutTouchID: isAllowed)
                return try await report(outcome, for: call.clientID)
            }
        }
    }

    private func openRequest(_ id: UUID) async throws -> PersonRequest {
        guard let request = await requests.open().first(where: { $0.id == id }) else {
            throw RemoteToolRefusal("This request is no longer open.")
        }
        return request
    }

    private func offer(for id: UUID) async throws -> (PersonRequest, PersonRequest.PasscodeOffer) {
        let request = try await openRequest(id)
        guard let offer = request.passcode else {
            throw RemoteToolRefusal("Tether can’t enter a passcode for this request. Answer it on the device.")
        }
        guard !request.isWorking else { throw RemoteToolRefusal("The passcode is being entered already.") }
        return (request, offer)
    }

    private func report(_ outcome: DeviceAutomation.Outcome, for browser: String) async throws -> RemoteToolOutput {
        switch outcome {
        case .done: return try Self.output(await list(for: browser), result: .accepted)
        case .doneNotSaved: return try Self.output(await list(for: browser), result: .acceptedNotSaved)
        case .noPasscode: throw RemoteToolRefusal("No passcode is saved for this device.")
        case .unsupported: throw RemoteToolRefusal("Tether can’t enter a passcode on this device.")
        case .rejected: throw RemoteToolRefusal("The saved passcode didn’t work, so Tether forgot it. Enter the passcode instead.")
        case .failed(let reason): throw RemoteToolRefusal(reason)
        }
    }

    /// The list once it is no longer the one the page has seen, or after a while as it is then.
    private func wait(seen: String?, for browser: String) async throws -> Listing {
        watch.begin()
        defer { watch.end() }
        // Before the list is read: a change between the two is not missed.
        let changes = requests.changes()
        let first = await list(for: browser)
        guard let seen, first.revision == seen else { return first }
        return try await withThrowingTaskGroup(of: Listing?.self) { group in
            defer { group.cancelAll() }
            group.addTask {
                for await _ in changes {
                    let now = await self.list(for: browser)
                    if now.revision != seen { return now }
                }
                return nil
            }
            group.addTask {
                try await Task.sleep(for: self.longestWait)
                return await self.list(for: browser)
            }
            for try await listing in group {
                if let listing { return listing }
            }
            throw CancellationError()
        }
    }
}
