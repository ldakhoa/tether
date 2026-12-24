import Foundation
import Observation
import TetherCore

/// The headless run's logic: turns what happens into event lines, numbers the open requests,
/// and routes the person's answers, typed or from a notification, to the approvals queue and
/// `HandoffCenter`. Whichever answer comes first wins; the queue and the centre drop the
/// request, which takes its notification and its prompt away.
///
/// It owns no streams, no terminal and no notification centre: `HeadlessSession` feeds it and
/// tests drive it with fakes.
@MainActor
final class HeadlessController {
    /// An open request, by what answers it.
    enum Key: Hashable, Sendable {
        case approval(UUID)
        case handoff(UUID)
    }

    /// Where an answer came from, for the line that reports it.
    private enum Source {
        case terminal
        case notification
    }

    struct Dependencies {
        var approvals: ApprovalCenter
        var handoffs: HandoffCenter
        /// Posts and removes the handoff notifications; nil posts none.
        var handoffNotifier: HandoffNotifier?
        /// Posts and removes the approval notifications; nil posts none.
        var approvalNotifications: (any ApprovalNotificationCenter)?
        /// Whether notifications may be posted, asking the first time.
        var notificationsAllowed: () async -> Bool = { true }
        var deviceName: (DeviceID) -> String? = { _ in nil }
        var devices: () -> [DeviceDescriptor] = { [] }
        var serverStatus: () -> String = { "" }
        var socketPath: String?
        /// Tether's own socket. When `socketPath` is another one (`tether headless --socket`), the
        /// commands this run suggests carry `--socket` so they reach this copy.
        var defaultSocketPath: String?
        var emit: (HeadlessEvent) -> Void
        /// Quits as Quit Tether does.
        var quit: () -> Void
        /// The run failed: the process should exit with an error status once it quits.
        var failed: () -> Void = {}
        /// Turns remote control in a web browser on for this run (`--remote-browser`); nil when
        /// this Tether cannot.
        var startRemoteBrowser: (@MainActor (HeadlessOptions.RemoteBrowser) async throws -> BrowserAccessForRun)?
    }

    let options: HeadlessOptions
    private let approvals: ApprovalCenter
    private let handoffs: HandoffCenter
    private let dependencies: Dependencies

    private var numbers: [Key: Int] = [:]
    /// Open requests, oldest first.
    private(set) var open: [Key] = []
    private var nextNumber = 1
    private var sources: [UUID: Source] = [:]
    /// The devices as last seen, to report what changed.
    private var knownDevices: [DeviceID: DeviceDescriptor]?
    private var hasStarted = false
    private var hasStopped = false

    init(options: HeadlessOptions, dependencies: Dependencies) {
        self.options = options
        self.approvals = dependencies.approvals
        self.handoffs = dependencies.handoffs
        self.dependencies = dependencies
    }

    /// Takes over the approvals' and the handoffs' callbacks: no panel, no Dock bounce; a line,
    /// a number and a notification instead.
    func attach() {
        approvals.policy.allowForThisRun(tools: options.allowedTools)
        approvals.onCurrentChange = nil
        approvals.onRequestQueued = { [weak self] request in self?.approvalQueued(request) }
        approvals.onRemove = { [weak self] request, ending in self?.approvalRemoved(request, ending) }
        let notifier = dependencies.handoffNotifier
        handoffs.onAdd = { [weak self, weak notifier] item in
            notifier?.requestAdded(item)
            self?.handoffAdded(item)
        }
        handoffs.onRemove = { [weak self, weak notifier] item, outcome in
            notifier?.requestRemoved(item)
            self?.handoffRemoved(item, outcome)
        }
        if let notifier {
            // A handoff answered from its notification: note where the answer came from.
            let answer = notifier.answer
            notifier.answer = { [weak self] id, outcome in
                if self?.numbers[.handoff(id)] != nil { self?.sources[id] = .notification }
                answer?(id, outcome)
            }
        }
        if let center = dependencies.approvalNotifications {
            center.registerApprovalActions()
            center.onApprovalResponse = { [weak self] id, action in self?.notificationAnswered(id, action) }
        }
        // Anything already waiting gets its number too.
        for request in approvals.requests { approvalQueued(request) }
        for item in handoffs.items { handoffAdded(item) }
    }

    // MARK: Start and stop

    /// The server reported its state. The first time it runs, the run has started; a failure
    /// before that ends the run, since a headless Tether is nothing without its server.
    func serverChanged(_ status: AgentServerStatus) {
        switch status {
        case .running where !hasStarted:
            hasStarted = true
            var fields: [String: HeadlessEvent.Value] = ["pid": .int(Int(ProcessInfo.processInfo.processIdentifier))]
            if let socket = dependencies.socketPath { fields["socket"] = .string(socket) }
            if !options.allowedTools.isEmpty { fields["allowed"] = .strings(options.allowedTools) }
            var message = "Tether is running headless (pid \(ProcessInfo.processInfo.processIdentifier))."
            if let socket = dependencies.socketPath { message += " MCP server on at \(socket)." }
            if !options.allowedTools.isEmpty {
                message += " Allowed without asking for this run: \(options.allowedTools.joined(separator: ", "))."
            }
            message += options.hasTerminal
                ? " Answers: y, a, d, n, done, status, quit."
                : " Answer approvals and requests from the Mac notifications."
            emit(.started, message, fields)
            startRemoteBrowser()
        case .failed(let reason) where !hasStarted:
            emit(.error, "The MCP server could not start: \(reason)")
            dependencies.failed()
            dependencies.quit()
        case .failed(let reason):
            emit(.error, "The MCP server failed: \(reason)")
        default:
            break
        }
    }

    /// `--remote-browser`: turns browser access on and says how to reach the page. Prints no
    /// pairing code: a code has a time limit and five tries and would sit in the log, so the page
    /// is given here and `tether remote browser` opens a code when someone is ready to use it. A
    /// failure (the page's port is taken) is an error line; the run goes on without it.
    private func startRemoteBrowser() {
        guard let remote = options.remoteBrowser else { return }
        guard let start = dependencies.startRemoteBrowser else {
            emit(.error, "Remote control in a web browser is not available in this Tether.", ["about": .string("remote_browser")])
            return
        }
        Task { [weak self] in
            do {
                let access = try await start(remote)
                self?.remoteBrowserStarted(access)
            } catch {
                self?.emit(
                    .error, "Remote control in a web browser could not start: \(error.localizedDescription)",
                    ["about": .string("remote_browser")]
                )
            }
        }
    }

    private func remoteBrowserStarted(_ access: BrowserAccessForRun) {
        let page = access.page.absoluteString
        let asksFirst = !options.allowedTools.contains("start_browser_pairing")
        var lines = [
            "Remote control in a web browser is on until Tether quits: \(page)",
            "From another machine: \(access.sshForward), then open \(page) there.",
        ]
        lines += access.networkPages.map { "On this network: \($0.absoluteString)" }
        if let fingerprint = access.certificateFingerprint { lines.append("Certificate SHA-256: \(fingerprint)") }
        if let problem = access.networkProblem { lines.append("On this network: not available: \(problem)") }
        lines += access.tailnetPages.map { "Over Tailscale: \($0.absoluteString)" }
        if !access.allowedHosts.isEmpty { lines.append("Proxy host names: \(access.allowedHosts.joined(separator: ", "))") }
        lines.append(
            "For a pairing code, run \(pairingCommand)"
                + (asksFirst ? "; it asks here first, since start_browser_pairing is not in --allow." : ".")
        )
        var fields: [String: HeadlessEvent.Value] = [
            "page": .string(page), "port": .int(Int(access.port)), "ssh_forward": .string(access.sshForward),
            "network": .strings(access.networkPages.map(\.absoluteString)),
            "tailnet": .strings(access.tailnetPages.map(\.absoluteString)), "allowed_hosts": .strings(access.allowedHosts),
            "remote_on_for_run": .bool(access.isOnForThisRun), "pairing_command": .string(pairingCommand),
            "pairing_asks_first": .bool(asksFirst),
        ]
        if let fingerprint = access.certificateFingerprint { fields["certificate_fingerprint"] = .string(fingerprint) }
        if let problem = access.networkProblem { fields["network_problem"] = .string(problem) }
        if let problem = access.tailnetProblem { fields["tailnet_problem"] = .string(problem) }
        emit(.remote, lines.joined(separator: "\n          "), fields)
        // Asked for and impossible, such as a Mac on no tailnet: an error of its own, so it is
        // not missed among the lines above. The page on this Mac still works.
        if let problem = access.tailnetProblem {
            emit(.error, "Over Tailscale: not available: \(problem)", ["about": .string("remote_browser")])
        }
    }

    /// `tether remote browser`, with `--socket` when this run serves another socket than Tether's own.
    var pairingCommand: String {
        guard let socket = dependencies.socketPath, socket != dependencies.defaultSocketPath else {
            return "tether remote browser"
        }
        return "tether remote browser --socket \(Self.shellWord(socket))"
    }

    /// `word` as one argument for a POSIX shell: as it is when it holds nothing the shell treats
    /// specially, otherwise in single quotes.
    static func shellWord(_ word: String) -> String {
        let plain = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/._-+:@%,=")
        if !word.isEmpty, word.unicodeScalars.allSatisfy(plain.contains) { return word }
        return "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    func stopped() {
        guard !hasStopped else { return }
        hasStopped = true
        emit(.stopped, "Tether stopped.")
    }

    // MARK: Devices

    func devicesChanged(_ list: [DeviceDescriptor]) {
        let current = Dictionary(list.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let before = knownDevices
        knownDevices = current
        // The registry's first list comes before it has loaded: wait for devices, then sum
        // them up in one line instead of a line per device.
        if list.isEmpty, before?.isEmpty ?? true { return }
        guard let known = before, !known.isEmpty else {
            let booted = list.filter(\.isBooted).map(\.name)
            var message = "\(list.count) \(list.count == 1 ? "device" : "devices")"
            message += booted.isEmpty ? ", none running." : "; running: \(booted.joined(separator: ", "))."
            emit(.device, message, ["change": .string("list"), "count": .int(list.count), "running": .strings(booted)])
            return
        }
        for device in list {
            guard let before = known[device.id] else {
                report(device, "added", "Added \(describe(device))")
                continue
            }
            if !before.isBooted, device.isBooted {
                report(device, "booted", "\(device.name) is running.")
            } else if before.isBooted, !device.isBooted {
                report(device, "shut_down", "\(device.name) shut down.")
            }
        }
        for device in known.values where current[device.id] == nil {
            report(device, "removed", "Removed \(describe(device))")
        }
    }

    private func describe(_ device: DeviceDescriptor) -> String {
        "\(device.name) (\(device.platform.rawValue) \(device.osVersion)\(device.isBooted ? ", running" : ""))."
    }

    private func report(_ device: DeviceDescriptor, _ change: String, _ message: String) {
        emit(.device, message, [
            "change": .string(change), "device": .string(device.id.rawValue), "name": .string(device.name),
            "state": .string(device.state.rawValue),
        ])
    }

    // MARK: Tool calls

    /// One line per finished call; a running call says nothing yet, except that watching the
    /// screen, which can last a long time, also gets a line when it starts.
    func activity(_ activity: AgentActivity) {
        let result: String
        let outcome: String
        switch activity.outcome {
        case .running:
            guard activity.isWatchingScreen else { return }
            (result, outcome) = ("started", "running")
        case .succeeded: (result, outcome) = ("done", "succeeded")
        case .denied: (result, outcome) = ("denied", "denied")
        case .failed(let reason): (result, outcome) = ("failed: \(reason)", "failed")
        }
        var fields: [String: HeadlessEvent.Value] = [
            "agent": .string(activity.client.name), "tool": .string(activity.tool),
            "summary": .string(activity.summary), "outcome": .string(outcome),
        ]
        var place = ""
        if let device = activity.deviceID {
            fields["device"] = .string(device.rawValue)
            place = " on \(dependencies.deviceName(device) ?? device.rawValue)"
        }
        if case .failed(let reason) = activity.outcome { fields["error"] = .string(reason) }
        emit(.call, "\(activity.client.name)\(place): \(activity.summary) — \(result)", fields)
    }

    // MARK: Approvals

    private func approvalQueued(_ request: ApprovalRequest) {
        let key = Key.approval(request.id)
        guard numbers[key] == nil else { return }
        let number = add(key)
        let device = request.deviceID.map { dependencies.deviceName($0) ?? $0.rawValue }
        let offersDontAskAgain = approvals.policy.canDontAskAgain(request)
        let choices: String
        if request.erasesData {
            choices = "y allow once · n deny (it erases data, so it is asked every time)"
        } else if request.askedEveryTime, !request.canStopAsking {
            choices = "y allow once · n deny (asked every time and never saved; only --allow \(request.tool) skips the question)"
        } else if request.askedEveryTime {
            // No `a`: the run is never allowed for a request asked every time.
            choices = offersDontAskAgain
                ? "y allow once · d allow once and don\u{2019}t ask again before \(request.client.name) does this · n deny (asked every time unless you choose d)"
                : "y allow once · n deny (asked every time; d is not offered because \(request.client.name) has not said who it is)"
        } else {
            choices = "y allow once · a allow \(request.tool) for this run · n deny"
        }
        let place = device.map { ", \($0)" } ?? ""
        var fields = requestFields(number, request.id)
        fields["agent"] = .string(request.client.name)
        fields["tool"] = .string(request.tool)
        fields["title"] = .string(request.title)
        fields["erases_data"] = .bool(request.erasesData)
        fields["asked_every_time"] = .bool(request.askedEveryTime)
        fields["dont_ask_again_offered"] = .bool(offersDontAskAgain)
        if request.askedEveryTime { fields["action"] = .string(request.actionKey) }
        if let device = request.deviceID { fields["device"] = .string(device.rawValue) }
        if let detail = request.detail { fields["detail"] = .string(detail) }
        emit(.approval, "#\(number) \(request.client.name) asks: \(request.title) (\(request.tool)\(place)). \(choices)", fields)
        postApprovalNotification(for: request, device: device)
    }

    private func postApprovalNotification(for request: ApprovalRequest, device: String?) {
        guard let center = dependencies.approvalNotifications else { return }
        let notification = ApprovalNotification.of(
            request, deviceName: device, offersDontAskAgain: approvals.policy.canDontAskAgain(request)
        )
        let allowed = dependencies.notificationsAllowed
        let id = request.id
        Task { [weak self] in
            guard await allowed(), self?.numbers[.approval(id)] != nil else { return }
            await center.post(notification)
            // Answered while it was being posted.
            if self?.numbers[.approval(id)] == nil { center.remove([id]) }
        }
    }

    private func approvalRemoved(_ request: ApprovalRequest, _ ending: ApprovalCenter.Ending) {
        dependencies.approvalNotifications?.remove([request.id])
        guard let number = remove(.approval(request.id)) else { return }
        let source = sources.removeValue(forKey: request.id)
        let what: String
        let answer: String
        switch ending {
        case .withdrawn: (what, answer) = ("withdrawn: the agent stopped waiting", "withdrawn")
        case .answered(let decision):
            switch decision {
            case .allowOnce: (what, answer) = ("allowed once", "allow_once")
            case .allowAlways where request.askedEveryTime:
                (what, answer) = ("allowed once; \(request.client.name) will not be asked about this again (Settings \u{25B8} Safety undoes it)", "dont_ask_again")
            case .allowForSession, .allowAlways: (what, answer) = ("allowed, and \(request.tool) for the rest of this run", "allow_for_run")
            case .deny: (what, answer) = ("denied", "deny")
            case .allowedEarlier: (what, answer) = ("allowed by an earlier choice", "allowed_earlier")
            case .allowedWithoutAsking: (what, answer) = ("allowed: Ask Before Risky Actions is off", "allowed_without_asking")
            }
        }
        var fields = requestFields(number, request.id)
        fields["answer"] = .string(answer)
        if let source { fields["from"] = .string(source == .terminal ? "terminal" : "notification") }
        emit(.answer, "#\(number) \(what)\(suffix(source)).", fields)
    }

    // MARK: Requests for the person

    private func handoffAdded(_ item: HandoffCenter.Item) {
        let key = Key.handoff(item.id)
        guard numbers[key] == nil else { return }
        let number = add(key)
        let device = item.deviceID.map { dependencies.deviceName($0) ?? $0.rawValue }
        var fields = requestFields(number, item.id)
        fields["title"] = .string(item.title)
        fields["text"] = .string(item.request.message)
        let requester = HandoffTitle.requester(of: item)
        if let requester { fields["from"] = .string(requester) }
        if let device = item.deviceID { fields["device"] = .string(device.rawValue) }
        let place = device.map { " on \($0)" } ?? ""
        emit(
            .request,
            requester.map {
                "#\(number) \(item.title)\(place). \($0): \(item.request.message) — type done when you have finished, or n to decline."
            } ?? "#\(number) \(item.title)\(place). \(item.request.message) It goes away with the prompt; type done to put it aside now.",
            fields
        )
    }

    private func handoffRemoved(_ item: HandoffCenter.Item, _ outcome: HandoffOutcome) {
        guard let number = remove(.handoff(item.id)) else { return }
        let source = sources.removeValue(forKey: item.id)
        let what = switch outcome {
        case .done: "done"
        case .declined: "declined"
        case .cancelled: "ended: nobody waits for it any more"
        }
        var fields = requestFields(number, item.id)
        fields["answer"] = .string(outcome.rawValue)
        if let source { fields["from"] = .string(source == .terminal ? "terminal" : "notification") }
        emit(.answer, "#\(number) \(what)\(suffix(source)).", fields)
    }

    // MARK: Answers

    /// A line typed in the terminal.
    func handle(line: String) {
        switch HeadlessCommand.parse(line) {
        case .nothing: return
        case .allow(let number): answerApproval(number, word: "y") { $0.resolve($1, with: .allowOnce) }
        case .allowForRun(let number): allowForRun(number)
        case .dontAskAgain(let number): dontAskAgain(number)
        case .deny(let number): deny(number)
        case .done(let number): finishHandoff(number)
        case .status: status()
        case .quit:
            emit(.reply, "Quitting…")
            dependencies.quit()
        case .help: emit(.reply, HeadlessCommand.summary)
        case .unknown(let text): emit(.reply, "Not an answer: “\(text)”. \(HeadlessCommand.summary)")
        }
    }

    private func answerApproval(_ number: Int?, word: String, _ answer: (ApprovalCenter, UUID) -> Void) {
        guard let key = target(number, word: word, accepts: { if case .approval = $0 { true } else { false } }),
              case .approval(let id) = key
        else { return }
        sources[id] = .terminal
        answer(approvals, id)
    }

    /// `a`. Not for a request asked every time that the person may stop being asked about: it
    /// has `d` instead, and the request stays open.
    private func allowForRun(_ number: Int?) {
        guard let key = target(number, word: "a", accepts: { if case .approval = $0 { true } else { false } }),
              case .approval(let id) = key, let request = approvals.requests.first(where: { $0.id == id })
        else { return }
        if request.askedEveryTime, !request.erasesData, !request.canStopAsking {
            let label = numbers[key].map { "#\($0)" } ?? "This request"
            emit(.reply, "\(label) is asked every time and never saved, so there is no a. Type y to allow it once or n to deny.")
            return
        }
        if request.canStopAsking {
            let label = numbers[key].map { "#\($0)" } ?? "This request"
            emit(.reply, "\(label) is asked every time, so there is no a. Type y to allow it once, "
                + (approvals.policy.canDontAskAgain(request) ? "d to allow it once and not be asked about it again, " : "")
                + "or n to deny.")
            return
        }
        sources[id] = .terminal
        approvals.allowForThisRun(id)
    }

    /// `d`: allow once and save "Don't ask again" for the agent and action, where it is offered.
    private func dontAskAgain(_ number: Int?) {
        guard let key = target(number, word: "d", accepts: { if case .approval = $0 { true } else { false } }),
              case .approval(let id) = key, let request = approvals.requests.first(where: { $0.id == id })
        else { return }
        let label = numbers[key].map { "#\($0)" } ?? "This request"
        guard approvals.policy.canDontAskAgain(request) else {
            if request.erasesData {
                emit(.reply, "\(label) erases data, so it is asked every time and d is not offered. Type y or n.")
            } else if request.askedEveryTime, !request.canStopAsking {
                emit(.reply, "\(label) is never saved, so d is not offered. Type y or n.")
            } else if request.askedEveryTime {
                emit(.reply, "d is not offered for \(label): \(request.client.name) has not said who it is, so there is no agent to remember. Type y or n.")
            } else {
                emit(.reply, "d is for requests asked every time. Type a to allow \(request.tool) for this run, y to allow once or n to deny.")
            }
            return
        }
        sources[id] = .terminal
        approvals.dontAskAgain(id)
    }

    private func deny(_ number: Int?) {
        guard let key = target(number, word: "n", accepts: { _ in true }) else { return }
        switch key {
        case .approval(let id):
            sources[id] = .terminal
            approvals.resolve(id, with: .deny)
        case .handoff(let id):
            sources[id] = .terminal
            handoffs.answer(id, with: .declined)
        }
    }

    private func finishHandoff(_ number: Int?) {
        guard let key = target(number, word: "done", accepts: { if case .handoff = $0 { true } else { false } }),
              case .handoff(let id) = key
        else { return }
        sources[id] = .terminal
        handoffs.answer(id, with: .done)
    }

    /// The request an answer is for: the numbered one, or the only one it can answer. Says why
    /// when there is none.
    private func target(_ number: Int?, word: String, accepts: (Key) -> Bool) -> Key? {
        if let number {
            guard let key = open.first(where: { numbers[$0] == number }) else {
                emit(.reply, "There is no open request #\(number).\(openList())")
                return nil
            }
            guard accepts(key) else {
                switch key {
                case .approval: emit(.reply, "#\(number) is an approval: type y \(number), a \(number), d \(number) or n \(number).")
                case .handoff: emit(.reply, "#\(number) is a request for you on the device: type done \(number) when you have finished, or n \(number) to decline.")
                }
                return nil
            }
            return key
        }
        let candidates = open.filter(accepts)
        switch candidates.count {
        case 0:
            emit(.reply, "Nothing is waiting for that answer.\(openList())")
            return nil
        case 1:
            return candidates[0]
        default:
            let list = candidates.compactMap { numbers[$0] }.map { "#\($0)" }.joined(separator: ", ")
            let example = candidates.last.flatMap { numbers[$0] } ?? 1
            emit(.reply, "\(candidates.count) requests are open (\(list)); add the number: \(word) \(example).")
            return nil
        }
    }

    private func openList() -> String {
        guard !open.isEmpty else { return "" }
        return " Open: " + open.compactMap { numbers[$0] }.map { "#\($0)" }.joined(separator: ", ") + "."
    }

    /// What the person chose on an approval notification. The request may already be answered
    /// from the terminal; then there is nothing left to do.
    func notificationAnswered(_ id: UUID, _ action: ApprovalNotificationAction) {
        guard numbers[.approval(id)] != nil else { return }
        sources[id] = .notification
        // A button that cannot apply (a stray Allow for This Run on a request asked every time)
        // answers nothing, and the request stays open for the terminal.
        let answered: Bool
        switch action {
        case .allow:
            approvals.resolve(id, with: .allowOnce)
            answered = true
        case .allowForRun: answered = approvals.allowForThisRun(id) != nil
        case .dontAskAgain: answered = approvals.dontAskAgain(id) != nil
        case .deny:
            approvals.resolve(id, with: .deny)
            answered = true
        }
        if !answered { sources.removeValue(forKey: id) }
    }

    // MARK: Status

    func status() {
        let devices = dependencies.devices()
        let running = devices.filter(\.isBooted).map(\.name)
        var lines = ["MCP server: \(dependencies.serverStatus())"]
        if let socket = dependencies.socketPath { lines.append("Socket: \(socket)") }
        lines.append("Devices: \(devices.count); running: \(running.isEmpty ? "none" : running.joined(separator: ", "))")
        let requests = open.compactMap { key -> String? in
            guard let number = numbers[key] else { return nil }
            switch key {
            case .approval(let id):
                return approvals.requests.first { $0.id == id }.map { "#\(number) \($0.client.name) asks: \($0.title)" }
            case .handoff(let id):
                return handoffs.item(id).map { "#\(number) \($0.title): \($0.request.message)" }
            }
        }
        lines.append(requests.isEmpty ? "Nothing is waiting for you." : "Waiting for you: " + requests.joined(separator: "; "))
        var fields: [String: HeadlessEvent.Value] = [
            "server": .string(dependencies.serverStatus()), "devices": .int(devices.count),
            "running": .strings(running), "open": .strings(requests),
        ]
        if let socket = dependencies.socketPath { fields["socket"] = .string(socket) }
        emit(.status, lines.joined(separator: "\n          "), fields)
    }

    // MARK: Helpers

    private func add(_ key: Key) -> Int {
        let number = nextNumber
        nextNumber += 1
        numbers[key] = number
        open.append(key)
        return number
    }

    private func remove(_ key: Key) -> Int? {
        guard let number = numbers.removeValue(forKey: key) else { return nil }
        open.removeAll { $0 == key }
        return number
    }

    func number(of key: Key) -> Int? { numbers[key] }

    private func requestFields(_ number: Int, _ id: UUID) -> [String: HeadlessEvent.Value] {
        ["number": .int(number), "id": .string(id.uuidString)]
    }

    private func suffix(_ source: Source?) -> String {
        switch source {
        case .terminal: " (typed here)"
        case .notification: " (from a notification)"
        case nil: ""
        }
    }

    private func emit(_ kind: HeadlessEvent.Kind, _ message: String, _ fields: [String: HeadlessEvent.Value] = [:]) {
        dependencies.emit(HeadlessEvent(kind: kind, message: message, fields: fields))
    }
}
