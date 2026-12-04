import Foundation
import Synchronization

/// One inspector connection to one page, shared by every session and channel a client opens on it.
///
/// A page takes one inspector connection at a time: a second `_rpc_forwardSocketSetup:` for a page
/// that already has one is ignored (no target is announced to it) while the first keeps working.
/// So the Web Inspector window and an agent's calls on the same page share this link instead of
/// connecting twice. Each member speaks the inspector protocol as if it had the page to itself:
///
/// - Command ids, outer and inside `Target.sendMessageToTarget`, are renumbered on the way out and
///   restored on the reply, which goes only to the member that asked.
/// - Events go to every member. A member that joins late is told about the page's current targets
///   (`Target.targetCreated`), as the page tells a new connection.
/// - The page enables a domain once per connection. A second `Console.enable` on a target is
///   answered here, with the messages logged so far replayed to that member only, so the others do
///   not see the console twice; `Console.disable` is not sent while another member is attached.
/// - `DOM.getDocument` resets the page's node ids for everyone. A member holding node ids is sent
///   `DOM.documentUpdated` when another member asks for the document: at once for a session, and
///   for a member that defers (the Web Inspector window) when the asking member leaves, so an
///   agent's call is not undone mid-way by the window asking for the document again.
/// - `Target.resume` from a member that did not ask targets to pause on start is answered here
///   while a member that did is attached (the Web Inspector resumes them once it has set them up).
/// - When the last member leaves, the link detaches from the page and closes its connection.
final class PageLink: Sendable {
    let page: WebInspectorPage
    private let connection: RWIConnection
    /// Names this link in the page's replies (`WIRDestinationKey`).
    private let sender = UUID().uuidString
    /// Delivers messages to members in order: inbound messages, replays to members joining and
    /// local replies.
    private let queue: DispatchQueue
    private let state = Mutex(State())
    private let onFinish: @Sendable () -> Void

    /// One user of the link. Messages and the close reason are delivered on the link's queue.
    final class Member: Sendable {
        let identifier = UUID()
        /// Receives `DOM.documentUpdated` caused by another member only when that member leaves.
        let defersDocumentUpdates: Bool
        fileprivate let link: PageLink
        fileprivate let handlers = Mutex<Handlers?>(nil)

        fileprivate struct Handlers {
            var receive: @Sendable (Data) -> Void
            var closed: @Sendable (WebInspectorError) -> Void
        }

        fileprivate init(link: PageLink, defersDocumentUpdates: Bool) {
            self.link = link
            self.defersDocumentUpdates = defersDocumentUpdates
        }

        var page: WebInspectorPage { link.page }

        /// Starts delivery. The page's current targets are announced first.
        func join(
            receive: @escaping @Sendable (Data) -> Void, closed: @escaping @Sendable (WebInspectorError) -> Void
        ) {
            handlers.withLock { $0 = Handlers(receive: receive, closed: closed) }
            link.join(self)
        }

        /// Sends one inspector protocol message, as the page would take it from its only inspector.
        func send(_ json: Data) throws {
            try link.send(json, from: self)
        }

        /// Shows or hides the device's highlight over the page's web view.
        func indicate(_ enabled: Bool) throws {
            try link.indicate(enabled)
        }

        /// Leaves the link; the last member to leave detaches from the page.
        func leave() async {
            await link.leave(self)
        }

        fileprivate func deliver(_ json: Data) {
            handlers.withLock { $0 }?.receive(json)
        }

        fileprivate func deliverClose(_ error: WebInspectorError) {
            let handlers = handlers.withLock { state -> Handlers? in
                defer { state = nil }
                return state
            }
            handlers?.closed(error)
        }
    }

    private struct Route {
        var member: UUID
        var original: JSONValue
        var method: String
        /// The target an inner command went to; nil for an outer command.
        var target: String?
    }

    private struct State {
        var members: [UUID: Member] = [:]
        var order: [UUID] = []
        var nextID = 1
        var outer: [Int: Route] = [:]
        var inner: [Int: Route] = [:]
        /// The page's targets in the order announced, with their latest `targetInfo`.
        var targets: [(id: String, info: JSONValue)] = []
        /// Targets (or `""` for a page without targets) whose console is enabled, and the console
        /// events received on them since, as the page sent them.
        var consoleEnabled: Set<String> = []
        var console: [String: [Data]] = [:]
        /// Members holding node ids from `DOM.getDocument`, by target.
        var documentHolders: [String: Set<UUID>] = [:]
        /// Deferred `DOM.documentUpdated`: the member that asked for the document → (holder, target).
        var deferredDocumentUpdates: [UUID: [(holder: UUID, target: String)]] = [:]
        var pauseOnStart: Set<UUID> = []
        /// Members that turned inspect mode on, by target.
        var inspectMode: [UUID: Set<String>] = [:]
        var closed = false
        var closeReason: WebInspectorError?
    }

    /// The most console messages kept for replaying to members that join later.
    static let consoleLimit = 1000

    init(page: WebInspectorPage, connection: RWIConnection, onFinish: @escaping @Sendable () -> Void) {
        self.page = page
        self.connection = connection
        self.onFinish = onFinish
        queue = DispatchQueue(label: "dev.tether.webinspector.link.\(page.pageIdentifier)")
    }

    /// Attaches to the page. Its targets are announced to members as they join.
    func start() throws {
        connection.listen { [weak self] message in
            guard let self else { return }
            self.queue.async { self.handle(message) }
        }
        connection.onClose { [weak self] in
            guard let self else { return }
            self.queue.async { self.finish(.disconnected) }
        }
        try connection.send(
            .socketSetup(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, sender: sender))
    }

    var isClosed: Bool { state.withLock { $0.closed } }

    func member(defersDocumentUpdates: Bool = false) -> Member {
        Member(link: self, defersDocumentUpdates: defersDocumentUpdates)
    }

    // MARK: Members

    fileprivate func join(_ member: Member) {
        queue.async { [self] in
            let (closed, targets) = state.withLock { state -> (WebInspectorError?, [JSONValue]) in
                if state.closed { return (state.closeReason ?? .disconnected, []) }
                state.members[member.identifier] = member
                state.order.append(member.identifier)
                return (nil, state.targets.map(\.info))
            }
            if let closed {
                member.deliverClose(closed)
                return
            }
            for info in targets {
                member.deliver(JSONValue.object(["method": "Target.targetCreated", "params": ["targetInfo": info]]).encoded())
            }
        }
    }

    fileprivate func leave(_ member: Member) async {
        let (wasLast, deferred, inspectTargets) = state.withLock { state -> (Bool, [(Member, String)], Set<String>) in
            guard !state.closed, state.members.removeValue(forKey: member.identifier) != nil else { return (false, [], []) }
            state.order.removeAll { $0 == member.identifier }
            state.outer = state.outer.filter { $0.value.member != member.identifier }
            state.inner = state.inner.filter { $0.value.member != member.identifier }
            state.pauseOnStart.remove(member.identifier)
            for key in state.documentHolders.keys { state.documentHolders[key]?.remove(member.identifier) }
            let deferred = (state.deferredDocumentUpdates.removeValue(forKey: member.identifier) ?? [])
                .compactMap { item in state.members[item.holder].map { ($0, item.target) } }
            for (holder, target) in deferred { state.documentHolders[target]?.remove(holder.identifier) }
            let inspect = state.inspectMode.removeValue(forKey: member.identifier) ?? []
            if state.members.isEmpty {
                // Closed now, so nothing joins a link that is detaching.
                state.closed = true
                state.closeReason = .disconnected
            }
            return (state.members.isEmpty, deferred, inspect)
        }
        member.deliverClose(.disconnected)
        if wasLast {
            onFinish()
            try? connection.send(
                .didClose(
                    connection: connection.identifier, application: page.applicationIdentifier,
                    page: page.pageIdentifier, sender: sender))
            // Let the message go out before the socket closes.
            try? await Task.sleep(for: .milliseconds(100))
            connection.close()
            return
        }
        // The page stays in inspect mode for the members left; turn off what this one turned on.
        for target in inspectTargets {
            sendOwn("DOM.setInspectModeEnabled", ["enabled": false], to: target)
            sendOwn("DOM.hideHighlight", nil, to: target)
        }
        queue.async {
            for (holder, target) in deferred { holder.deliver(Self.event("DOM.documentUpdated", [:], target: target)) }
        }
    }

    /// Closes every member with `reason` and detaches.
    private func finish(_ reason: WebInspectorError) {
        let members = state.withLock { state -> [Member]? in
            if state.closed { return nil }
            state.closed = true
            state.closeReason = reason
            defer {
                state.members.removeAll()
                state.order.removeAll()
                state.outer.removeAll()
                state.inner.removeAll()
            }
            return state.order.compactMap { state.members[$0] }
        }
        guard let members else { return }
        onFinish()
        if reason != .disconnected { connection.close() }
        for member in members { member.deliverClose(reason) }
    }

    // MARK: Outgoing

    fileprivate func send(_ json: Data, from member: Member) throws {
        guard let message = try? JSONValue.parse(json), let method = message["method"]?.stringValue,
            let original = message["id"]
        else { throw WebInspectorError.malformedResponse("a message to the page must be a command with an id and a method") }
        var local: [Data] = []
        let prepared = try state.withLock { state -> Data? in
            if state.closed { throw state.closeReason ?? .disconnected }
            guard state.members[member.identifier] != nil else { throw WebInspectorError.disconnected }
            let outerID = Self.nextID(&state)
            var rewritten = message
            rewritten = rewritten.setting("id", .number(Double(outerID)))
            switch method {
            case "Target.sendMessageToTarget":
                guard let target = message["params"]?["targetId"]?.stringValue,
                    let text = message["params"]?["message"]?.stringValue,
                    let inner = try? JSONValue.parse(Data(text.utf8)), let innerMethod = inner["method"]?.stringValue,
                    let innerOriginal = inner["id"]
                else { break }
                if let answer = Self.answerLocally(innerMethod, inner["params"], target: target, member: member, &state) {
                    local.append(Self.reply(original, [:]))
                    local += answer.events.map { Self.wrap($0, target: target) }
                    local.append(Self.wrap(Self.reply(innerOriginal, answer.result), target: target))
                    return nil
                }
                Self.observeCommand(innerMethod, inner["params"], target: target, member: member, &state)
                let innerID = Self.nextID(&state)
                var renumbered = inner
                renumbered = renumbered.setting("id", .number(Double(innerID)))
                state.inner[innerID] = Route(
                    member: member.identifier, original: innerOriginal, method: innerMethod, target: target)
                rewritten = rewritten.setting(
                    "params",
                    (rewritten["params"] ?? [:]).setting(
                        "message", .string(String(decoding: renumbered.encoded(), as: UTF8.self))))
            case "Target.setPauseOnStart":
                if message["params"]?["pauseOnStart"]?.boolValue == true {
                    state.pauseOnStart.insert(member.identifier)
                } else {
                    state.pauseOnStart.remove(member.identifier)
                }
            case "Target.resume":
                if !state.pauseOnStart.contains(member.identifier), !state.pauseOnStart.isEmpty {
                    local.append(Self.reply(original, [:]))
                    return nil
                }
            default:
                // A page without targets takes commands directly.
                if let answer = Self.answerLocally(method, message["params"], target: "", member: member, &state) {
                    local += answer.events
                    local.append(Self.reply(original, answer.result))
                    return nil
                }
                Self.observeCommand(method, message["params"], target: "", member: member, &state)
            }
            state.outer[outerID] = Route(member: member.identifier, original: original, method: method, target: nil)
            return rewritten.encoded()
        }
        if !local.isEmpty {
            let replies = local
            queue.async { for json in replies { member.deliver(json) } }
        }
        guard let prepared else { return }
        try sendData(prepared)
    }

    /// Sends a command of the link's own (its reply is dropped).
    private func sendOwn(_ method: String, _ params: JSONValue?, to target: String) {
        let data = state.withLock { state -> Data in
            let id = Self.nextID(&state)
            let command = InspectorMessage.command(id: id, method: method, params: params)
            guard !target.isEmpty else { return command }
            return InspectorMessage.command(
                id: Self.nextID(&state), method: "Target.sendMessageToTarget",
                params: ["targetId": .string(target), "message": .string(String(decoding: command, as: UTF8.self))])
        }
        try? sendData(data)
    }

    private func sendData(_ json: Data) throws {
        try connection.send(
            .socketData(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, sender: sender, json: json))
    }

    fileprivate func indicate(_ enabled: Bool) throws {
        try connection.send(
            .indicateWebView(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, enabled: enabled))
    }

    private static func nextID(_ state: inout State) -> Int {
        defer { state.nextID += 1 }
        return state.nextID
    }

    /// A command answered here instead of by the page: its result and the events sent before it.
    private static func answerLocally(
        _ method: String, _ params: JSONValue?, target: String, member: Member, _ state: inout State
    ) -> (result: JSONValue, events: [Data])? {
        switch method {
        case "Console.enable" where state.consoleEnabled.contains(target):
            return ([:], state.console[target] ?? [])
        case "Console.disable" where state.members.count > 1:
            return ([:], [])
        default:
            return nil
        }
    }

    /// Notes what a forwarded command changes for the other members.
    private static func observeCommand(
        _ method: String, _ params: JSONValue?, target: String, member: Member, _ state: inout State
    ) {
        switch method {
        case "Console.enable":
            state.consoleEnabled.insert(target)
        case "Console.disable":
            state.consoleEnabled.remove(target)
            state.console[target] = nil
        case "DOM.setInspectModeEnabled":
            if params?["enabled"]?.boolValue == true {
                state.inspectMode[member.identifier, default: []].insert(target)
            } else {
                state.inspectMode[member.identifier]?.remove(target)
            }
        default:
            break
        }
    }

    // MARK: Incoming

    private func handle(_ message: InboundMessage) {
        switch message {
        case .data(_, let destination, let json) where destination == sender:
            handlePageMessage(json)
        case .applicationDisconnected(let application) where application == page.applicationIdentifier:
            finish(.pageClosed)
        case .listing(let application, let pages) where application == page.applicationIdentifier:
            // Sent unasked whenever the application's pages change: a closed tab or web view.
            if !pages.contains(where: { $0.identifier == page.pageIdentifier }) { finish(.pageClosed) }
        default:
            break
        }
    }

    private func handlePageMessage(_ json: Data) {
        guard let message = try? JSONValue.parse(json) else { return }
        if let id = message["id"]?.intValue {
            let (member, route) = state.withLock { state -> (Member?, Route?) in
                guard let route = state.outer.removeValue(forKey: id) else { return (nil, nil) }
                return (state.members[route.member], route)
            }
            guard let member, let route else { return }
            member.deliver(message.setting("id", route.original).encoded())
            return
        }
        guard let method = message["method"]?.stringValue else { return }
        let params = message["params"] ?? [:]
        switch method {
        case "Target.dispatchMessageFromTarget":
            guard let target = params["targetId"]?.stringValue, let text = params["message"]?.stringValue,
                let inner = try? JSONValue.parse(Data(text.utf8))
            else { return }
            if let id = inner["id"]?.intValue {
                handleInnerReply(id, inner, target: target)
                return
            }
            observeEvent(inner["method"]?.stringValue ?? "", inner["params"] ?? [:], raw: Data(text.utf8), target: target)
        case "Target.targetCreated":
            guard let info = params["targetInfo"], let id = info["targetId"]?.stringValue else { break }
            state.withLock { state in
                state.targets.removeAll { $0.id == id }
                state.targets.append((id, info))
            }
        case "Target.didCommitProvisionalTarget":
            guard let new = params["newTargetId"]?.stringValue else { break }
            let old = params["oldTargetId"]?.stringValue
            state.withLock { state in
                if let old { Self.forget(old, &state) }
                if let index = state.targets.firstIndex(where: { $0.id == new }) {
                    state.targets[index].info = state.targets[index].info.setting("isProvisional", false)
                        .setting("isPaused", false)
                }
            }
        case "Target.targetDestroyed":
            guard let id = params["targetId"]?.stringValue else { break }
            state.withLock { Self.forget(id, &$0) }
        default:
            observeEvent(method, params, raw: json, target: "")
        }
        broadcast(json)
    }

    private func handleInnerReply(_ id: Int, _ inner: JSONValue, target: String) {
        let (member, route, immediate) = state.withLock { state -> (Member?, Route?, [Member]) in
            guard let route = state.inner.removeValue(forKey: id) else { return (nil, nil, []) }
            var immediate: [Member] = []
            if route.method == "DOM.getDocument", inner["error"] == nil {
                // The page's node ids were reset for every member holding them.
                for holder in state.documentHolders[target] ?? [] where holder != route.member {
                    guard let other = state.members[holder] else { continue }
                    if other.defersDocumentUpdates {
                        state.deferredDocumentUpdates[route.member, default: []].append((holder, target))
                    } else {
                        immediate.append(other)
                        state.documentHolders[target]?.remove(holder)
                    }
                }
                state.documentHolders[target, default: []].insert(route.member)
            }
            return (state.members[route.member], route, immediate)
        }
        guard let member, let route else { return }
        member.deliver(Self.wrap(inner.setting("id", route.original).encoded(), target: target))
        for other in immediate { other.deliver(Self.event("DOM.documentUpdated", [:], target: target)) }
    }

    /// Keeps what members joining later are replayed, and forgets node ids the page reset.
    private func observeEvent(_ method: String, _ params: JSONValue, raw: Data, target: String) {
        state.withLock { state in
            switch method {
            case "Console.messageAdded", "Console.messageRepeatCountUpdated":
                guard state.consoleEnabled.contains(target) else { return }
                state.console[target, default: []].append(raw)
                if let count = state.console[target]?.count, count > Self.consoleLimit {
                    state.console[target]?.removeFirst(count - Self.consoleLimit)
                }
            case "Console.messagesCleared":
                state.console[target] = []
            case "DOM.documentUpdated":
                state.documentHolders[target] = []
                for key in state.deferredDocumentUpdates.keys {
                    state.deferredDocumentUpdates[key]?.removeAll { $0.target == target }
                }
            default:
                break
            }
        }
    }

    private static func forget(_ target: String, _ state: inout State) {
        state.targets.removeAll { $0.id == target }
        state.consoleEnabled.remove(target)
        state.console[target] = nil
        state.documentHolders[target] = nil
        state.inner = state.inner.filter { $0.value.target != target }
    }

    private func broadcast(_ json: Data) {
        let members = state.withLock { state in state.order.compactMap { state.members[$0] } }
        for member in members { member.deliver(json) }
    }

    // MARK: Messages

    private static func reply(_ id: JSONValue, _ result: JSONValue) -> Data {
        JSONValue.object(["result": result, "id": id]).encoded()
    }

    private static func wrap(_ inner: Data, target: String) -> Data {
        guard !target.isEmpty else { return inner }
        return JSONValue.object([
            "method": "Target.dispatchMessageFromTarget",
            "params": ["targetId": .string(target), "message": .string(String(decoding: inner, as: UTF8.self))],
        ]).encoded()
    }

    private static func event(_ method: String, _ params: JSONValue, target: String) -> Data {
        wrap(JSONValue.object(["method": .string(method), "params": params]).encoded(), target: target)
    }
}

extension JSONValue {
    /// The object with `key` set to `value` (an object is made of anything else).
    func setting(_ key: String, _ value: JSONValue) -> JSONValue {
        var entries = objectValue ?? [:]
        entries[key] = value
        return .object(entries)
    }
}
