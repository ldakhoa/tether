#if os(macOS)
import Foundation
import Synchronization

/// Network capture for paired browsers: the person's second consent, and the captures browsers
/// started.
///
/// The `network_*` tools are offered to a browser only while the person allows network capture
/// in the browser, apart from the debugging tools as a whole, because what they record shows
/// credentials as the device's apps sent them. The core makes the same check
/// (`tether_core::tools::remote`), from `RemoteToolCall.allowsNetworkCapture`.
///
/// A capture a browser starts belongs to that paired browser until it is stopped. When the
/// browser's last connection closes and it does not come back within `grace` (a reload or a
/// short drop comes back), the capture is stopped, so a closed tab does not leave a device's
/// traffic recorded. A capture that was already running when the browser asked, such as one
/// started on the Mac, is never the browser's and is never stopped this way.
///
/// On a Mac that keeps device sessions, a capture belongs to the session that started it as well.
/// When that session ends, before anyone else gets the device, the capture is stopped if it still
/// runs, which puts the device's network settings back (`endCapture`). What it recorded stays, for
/// the person at the Mac; a person in a browser sees only the requests recorded since their own
/// session had the device to itself (`RemoteToolCall.sessionSince`), whoever started the capture, so the next holder
/// cannot read them. Cleanup names the capture returned by the start, so it leaves a later
/// capture started at the Mac alone, even if it starts while cleanup is waiting to stop the old one.
final class BrowserNetworkCapture: Sendable {
    /// Network tools have this prefix in the core's catalog.
    static func isNetworkTool(_ name: String) -> Bool { name.hasPrefix("network_") }

    static let turnedOff =
        "Network capture in the browser is turned off on the Mac (Settings > Remote > Allow Network Capture in the Browser)."

    private typealias Cleanup = RemoteToolCall.NetworkCleanup

    /// The pairing matters even when two browsers share a single Fleet session.
    fileprivate struct Origin {
        let clientID: String
        let name: String
        let epoch: UInt64
    }

    /// Keep the original consent and pairing through tool discovery, device
    /// admission and the proxy reply. An early refusal releases the count too.
    final class Admission: Sendable {
        fileprivate let origin: Origin
        private let capture: BrowserNetworkCapture

        fileprivate init(_ origin: Origin, capture: BrowserNetworkCapture) {
            self.origin = origin
            self.capture = capture
        }

        deinit {
            capture.state.withLock { $0.finishedChange(origin.clientID) }
        }
    }

    static func changesCapture(_ tool: String) -> Bool {
        tool == "network_start" || tool == "network_stop"
    }

    func admitChange(from clientID: String, name: String) -> Admission? {
        state.withLock { state in
            guard state.allowed else { return nil }
            state.changes[clientID, default: 0] += 1
            return Admission(Origin(clientID: clientID, name: name, epoch: state.epoch), capture: self)
        }
    }

    /// A disconnect covers one pairing. A change in consent covers all pairings.
    /// Neither stops a capture admitted after the change.
    private struct AutomaticStop {
        let epoch: UInt64
        let clientID: String?
        let runner: any RemoteToolRunner
        let clientName: @Sendable (String) -> String
        let log: @Sendable (String) -> Void
        var routeOnly = false
        var retryDelay: TimeInterval = 1
        var retryAt: Date?

        func covers(_ origin: Origin) -> Bool {
            origin.epoch < epoch && (clientID == nil || clientID == origin.clientID)
        }

        func origin(for candidate: (key: Cleanup, value: Candidate)) -> Origin? {
            guard !routeOnly || candidate.key == .routeReset else { return nil }
            return candidate.value.origins.first(where: covers)
        }

        func covers(_ candidate: (key: Cleanup, value: Candidate)) -> Bool {
            origin(for: candidate) != nil
        }

        private func includes(_ other: AutomaticStop) -> Bool {
            (!routeOnly || other.routeOnly) && epoch >= other.epoch
                && (clientID == nil || clientID == other.clientID)
        }

        /// A delayed retry cannot replace a newer withdrawal. A route-only
        /// retry never supersedes an obligation to stop a live capture.
        func enqueue(in waiting: inout [AutomaticStop]) {
            if waiting.contains(where: { $0.includes(self) }) { return }
            waiting.removeAll(where: includes)
            waiting.append(self)
        }
    }

    /// Count proxy changes through publication of their replies. Even a Stop
    /// without a browser receipt, or a failed Start that observed a clean or
    /// replaced proxy, can resolve an earlier receipt or route reset.
    private struct DeviceChanges {
        var running = 0
        var overlapped = false
        var mayHaveSettled = false
    }

    private struct State {
        var deviceChanges: [String: DeviceChanges] = [:]
        var allowed = false
        var refusal = BrowserNetworkCapture.turnedOff
        var grace: Duration = .seconds(60)
        var owners: [String: Owner] = [:]
        /// Waits for a paired browser to reconnect.
        var releases: [String: Task<Void, Never>] = [:]
        /// Only one automatic or session stop can run on a device at a time.
        var stops: [String: (session: UUID?, task: Task<Void, Never>)] = [:]
        var ending: Set<String> = []
        var queued: [String: [AutomaticStop]] = [:]
        var retries: [String: [AutomaticStop]] = [:]
        var timers: [String: (deadline: Date, task: Task<Void, Never>)] = [:]

        /// Keep the stop request until calls that may have started a capture return.
        var epoch: UInt64 = 0
        var changes: [String: Int] = [:]
        var withdrawn: AutomaticStop?
        var disconnected: [String: AutomaticStop] = [:]

        mutating func finishedChange(_ client: String) {
            if let count = changes[client], count > 1 {
                changes[client] = count - 1
            } else {
                changes[client] = nil
                disconnected[client] = nil
            }
            if changes.isEmpty { withdrawn = nil }
        }

        func stop(for origin: Origin) -> AutomaticStop? {
            if let withdrawn, withdrawn.covers(origin) { return withdrawn }
            if let left = disconnected[origin.clientID], left.covers(origin) { return left }
            return nil
        }
    }

    /// Give each published candidate its own identity so a newer reset with the
    /// same enum key and origin is not mistaken for an earlier snapshot's entry.
    private struct Candidate {
        let id = UUID()
        let origins: [Origin]

        init(origin: Origin) {
            origins = [origin]
        }

        // A poll can identify an idle route, but cannot tell which pairing left
        // it behind. Each possible pairing can trigger the conditional reset.
        // Keep one entry per pairing, including its earliest outstanding retry.
        init(resetFor origins: [Origin]) {
            let earliest = Dictionary(origins.map { ($0.clientID, $0) }, uniquingKeysWith: {
                $0.epoch <= $1.epoch ? $0 : $1
            })
            self.origins = earliest.values.sorted { ($0.epoch, $0.clientID) < ($1.epoch, $1.clientID) }
        }
    }

    /// Always replace the entire snapshot when a receipt or pending reset changes.
    /// A reply about an earlier snapshot cannot then clear any part of the new one.
    private struct Owner {
        let id = UUID()
        let session: UUID?
        let candidates: [Cleanup: Candidate]
        // Once handover starts, DeviceSessions owns retries for this session.
        var handedOver = false
        // A status poll can narrow a snapshot without publishing a new proxy change.
        var changeID = UUID()

        var origins: [Origin] { candidates.values.flatMap(\.origins) }

        func pendingRoute(afterAttempt: Bool = false) -> Owner {
            // An actual reset supersedes earlier observations even if the
            // remaining work still consists of the same route alone. A poll
            // only narrows the existing snapshot.
            var route = self
            if candidates.count != 1 || candidates[.routeReset] == nil {
                route = Owner(
                    session: session, candidates: [.routeReset: Candidate(resetFor: origins)],
                    handedOver: handedOver, changeID: changeID)
            }
            // Preserve candidate identity when a retry did not replace
            // anything. A later Start can still confirm its own new capture.
            if afterAttempt { route.changeID = UUID() }
            return route
        }

        /// The host compares the id with the live capture inside the stop operation.
        /// A route reset alone can never stop a replacement capture.
        func cleanup(for status: Status) throws -> Cleanup? {
            guard status.capturing else { return status.routeResetPending == true ? .routeReset : nil }
            guard candidates.keys.contains(where: { $0 != .routeReset }) else { return nil }
            let live = Cleanup.capture(status.captureID)
            if candidates[live] != nil { return live }
            if status.captureID == nil || candidates[.capture(nil)] != nil {
                throw RemoteToolRefusal("Could not verify which network capture is running.")
            }
            return nil
        }

        /// A clean status, or a live capture this owner cannot stop, confirms
        /// that any previous capture and route reset are already gone.
        func confirmsSettled(for status: Status) -> Bool {
            guard status.clean || (status.capturing && status.routeResetPending != true) else { return false }
            do {
                return try cleanup(for: status) == nil
            } catch {
                return false
            }
        }
    }

    /// Older runners and the demo only report whether capture is running.
    private struct Status: Decodable {
        let capturing: Bool
        let routeResetPending: Bool?
        var captureID: UInt64?
        var clean: Bool { !capturing && routeResetPending == false }

        static func read(_ output: RemoteToolOutput) -> Status? {
            guard !output.isError, var status = try? JSONDecoder().decode(Status.self, from: Data(output.text.utf8))
            else { return nil }
            status.captureID = output.captureID
            return status
        }
    }

    private let state = Mutex(State())
    private let clock: any SessionClock

    init(clock: any SessionClock = SystemSessionClock()) {
        self.clock = clock
    }

    var allowed: Bool {
        get { state.withLock { $0.allowed } }
        set { state.withLock { $0.allowed = newValue } }
    }

    /// What a browser is told while capture is not allowed.
    var refusal: String {
        get { state.withLock { $0.refusal } }
        set { state.withLock { $0.refusal = newValue } }
    }

    var grace: Duration {
        get { state.withLock { $0.grace } }
        set { state.withLock { $0.grace = newValue } }
    }

    /// The devices whose capture `clientID` started and has not stopped. For tests.
    func devices(startedBy clientID: String) -> [String] {
        state.withLock { state in
            state.owners.compactMap { device, owner in
                owner.origins.contains { $0.clientID == clientID } ? device : nil
            }.sorted()
        }
    }

    /// A new resource gets its own first attempt. A report about the same
    /// pending route must not postpone an existing retry.
    enum CleanupUpdate: Sendable {
        case register, refresh, settled
    }

    /// Runs one browser call and records the result while the session still holds its work ticket.
    func run(
        _ call: RemoteToolCall, deviceSession: UUID? = nil, admission: Admission? = nil,
        on runner: any RemoteToolRunner, onCleanup: (CleanupUpdate) async -> Void = { _ in }
    ) async throws -> RemoteToolOutput {
        guard Self.isNetworkTool(call.tool) else { return try await runner.call(call) }
        var call = call
        call.allowsNetworkCapture = true
        let start = call.tool == "network_start"
        let device = call.deviceID
        let change = Self.changesCapture(call.tool)
        let ticket = admission ?? (change ? admitChange(from: call.clientID, name: call.clientName) : nil)
        defer { withExtendedLifetime(ticket) {} }
        let (before, origin) = try state.withLock { state -> (Owner?, Origin) in
            let origin = ticket?.origin ?? Origin(clientID: call.clientID, name: call.clientName, epoch: state.epoch)
            guard state.allowed, !change || (ticket != nil && origin.clientID == call.clientID && state.stop(for: origin) == nil)
            else { throw RemoteToolRefusal(state.refusal, code: .unsupported) }
            return (state.owners[device], origin)
        }
        @Sendable func status(_ call: RemoteToolCall) async -> Status? {
            var request = call
            request.networkChange = nil
            request.tool = "network_status"
            request.argumentsJSON = #"{"format":"json"}"#
            return (try? await runner.call(request)).flatMap(Status.read)
        }
        let preflight = start ? await status(call) : nil
        if start, preflight == nil, deviceSession != nil {
            throw RemoteToolRefusal("Could not check whether network capture is already running.")
        }

        // A withdrawal can arrive after the proxy has acted. Recheck outside the cancelled
        // task and prefer the receipt from the proxy over what an earlier status suggested.
        func remember(_ output: RemoteToolOutput?) async {
            guard change else { return }
            let failed = output?.isError != false
            let receipt = call.startReceipt?.confirmed
            let started = start && (receipt.map { $0.captureID != nil } ?? (preflight?.capturing == false))
            let stopped = !start && !failed
            guard failed || started || stopped else { return }
            let checked = stopped ? before : state.withLock { state in
                let owner = state.owners[device]
                // All earlier changes have published and left no receipt.
                // This failure's status read is already the final check,
                // unless another change begins while it is outstanding.
                if failed, owner == nil, state.deviceChanges[device]?.running == 1 {
                    state.deviceChanges[device]?.overlapped = false
                }
                return owner
            }
            let needsStatus = failed || (start && checked != nil && checked?.id != before?.id)
            let now = needsStatus ? await Task { [call] in await status(call) }.value : nil
            var update: CleanupUpdate? = !start && failed ? .refresh : nil
            func record(in state: inout State, observed: Status?, confirmedStop: Bool) {
                let current = state.owners[device]
                let competing = current != nil && current?.id != before?.id
                let captureID = receipt?.captureID ?? output?.captureID
                var candidates: [Cleanup: Candidate] = [:]

                // A lost stop reply, or a failed setup after a Mac stop, can
                // leave a receipt even after the proxy and its route are off.
                if confirmedStop || observed?.clean == true {
                    if let current, current.session == deviceSession {
                        state.owners[device] = nil
                        updateRetries(on: device, in: &state)
                        update = .settled
                    }
                    return
                }

                // A successful Stop never creates work for a newer owner.
                if stopped { return }
                if start && started && observed?.capturing != false {
                    let id = captureID ?? (failed && !competing ? observed?.captureID : nil)
                    if competing, let current {
                        if let live = observed?.captureID {
                            // Across session boundaries only a confirmed live receipt can win.
                            guard id == live else { return }
                        } else {
                            guard current.session == deviceSession, id != nil else { return }
                            // A successful start supersedes entries already present in its
                            // snapshot. Concurrent updates keep their newer candidate ids.
                            candidates = current.candidates.filter { before?.candidates[$0.key]?.id != $0.value.id }
                        }
                    }
                    // A newly confirmed capture needs its own first stop even
                    // when a different reset in this session is waiting to retry.
                    candidates[.capture(id)] = Candidate(origin: origin)
                    update = .register
                } else {
                    // A failed start or stop can leave a route to restore. When
                    // status is inconclusive, keep every possible live id as well.
                    if let current, current.session != deviceSession { return }
                    if let observed {
                        if let current, current.confirmsSettled(for: observed) {
                            state.owners[device] = nil
                            updateRetries(on: device, in: &state)
                            update = .settled
                            return
                        }
                        guard !observed.capturing, observed.routeResetPending == true else { return }
                    }
                    // A clean preflight rules out the old receipt, even if a poll
                    // narrowed it to a pending reset while this start was running.
                    // A concurrent change or an already pending route is ambiguous.
                    let cleanStart = preflight?.capturing == false && preflight?.routeResetPending == false
                    let outstanding = cleanStart && current?.changeID == before?.changeID ? nil : current
                    if observed == nil { candidates = outstanding?.candidates ?? [:] }
                    update = !start || outstanding != nil ? .refresh : .register
                    candidates[.routeReset] = Candidate(resetFor: (outstanding?.origins ?? []) + [origin])
                }
                let owner = Owner(
                    session: deviceSession, candidates: candidates,
                    handedOver: current?.session == deviceSession && current?.handedOver == true)
                state.owners[device] = owner
                updateRetries(on: device, in: &state)
                if let stop = state.stop(for: origin) {
                    schedule(stop, on: device, in: &state)
                }
                if deviceSession == nil, let route = candidates[.routeReset]?.origins.first {
                    // There may be no disconnect, and no session cleanup, after
                    // the user clicks Stop or a start fails to restore the route.
                    let reset = AutomaticStop(
                        epoch: route.epoch &+ 1, clientID: route.clientID, runner: runner,
                        clientName: { _ in route.name }, log: { _ in }, routeOnly: true)
                    retry(reset, on: device, in: &state)
                }
            }
            // A competing poll or Stop can publish a pending reset after
            // this Stop restored routing. Check the new snapshot once. A
            // stale or inconclusive reply cannot retire newer work.
            var recheckOwner: Owner?
            let recheck = state.withLock { state in
                let current = state.owners[device]
                let stable = current?.id == checked?.id
                if start, let observed = now {
                    if !stable, current == nil, !observed.capturing, observed.routeResetPending == true {
                        // A clean poll retired the old owner while our sample
                        // was in flight. Verify that routing still needs work.
                        return true
                    }
                    // A confirmed capture can already have been replaced on
                    // the Mac by the time its Start reaches the browser.
                    let replaced: Bool
                    if let created = receipt?.captureID ?? output?.captureID, let live = observed.captureID {
                        replaced = created != live
                    } else {
                        replaced = false
                    }
                    // Reconcile an existing obligation. With no prior
                    // owner a withdrawal still needs its own exact-ID
                    // stop, even when the Mac has already replaced it.
                    let displaced = replaced && (checked != nil || current != nil)
                    if observed.clean || (observed.capturing && observed.routeResetPending != true && (!started || displaced)) {
                        state.deviceChanges[device]?.mayHaveSettled = true
                        // A clean poll may have retired the receipt. Never
                        // recreate a reset from an obsolete observation.
                        guard let current, current.session == deviceSession else { return false }
                        if !stable || state.deviceChanges[device]?.overlapped == true {
                            // A concurrent poll can narrow the owner without
                            // counting as another Start or Stop. Preserve any
                            // existing retry until the last reply rechecks it.
                            state.deviceChanges[device]?.overlapped = true
                            return false
                        }
                        if current.confirmsSettled(for: observed) {
                            record(in: &state, observed: nil, confirmedStop: true)
                        }
                        return false
                    }
                }
                if !start, !stable || current?.changeID != checked?.changeID {
                    if let current, current.session != deviceSession { return false }
                    if current == nil && (stopped || now?.clean == true) {
                        // A clean poll already retired this receipt.
                        update = .settled
                        return false
                    }
                    recheckOwner = current
                    return true
                }
                record(in: &state, observed: stable ? now : nil, confirmedStop: stopped)
                return false
            }
            if recheck {
                let fresh = await Task { [call] in await status(call) }.value
                state.withLock { state in
                    let current = state.owners[device]
                    if start {
                        guard current == nil else { return }
                        // A live replacement also rules out this idle reset.
                        // Never infer ownership of a capture from a later read.
                        if fresh?.clean == true || fresh?.capturing == true { return }
                        record(in: &state, observed: now, confirmedStop: false)
                        return
                    }
                    if current == nil && (recheckOwner != nil || fresh?.clean == true) {
                        update = .settled
                        return
                    }
                    // Keep the original retry if we still cannot rule out
                    // a reset. Never replace a live id with the status sample.
                    let settled: Bool
                    if let current, let fresh, current.id == recheckOwner?.id, current.changeID == recheckOwner?.changeID {
                        settled = current.confirmsSettled(for: fresh)
                    } else {
                        settled = false
                    }
                    record(in: &state, observed: nil, confirmedStop: settled)
                }
            }
            // A dispatched stop that failed can still require a follow-up to
            // an active cleanup. DeviceSessions preserves its existing backoff.
            if let update { await onCleanup(update) }
        }

        // Status replies can arrive in any order. Once the last overlapping
        // change publishes, resolve any remaining route reset against the
        // proxy itself, still inside the last caller's work ticket.
        func finishChange(_ output: RemoteToolOutput?) async {
            if call.networkChange?.wasSkipped != true { await remember(output) }
            let pending = state.withLock { state -> Owner? in
                guard var group = state.deviceChanges[device] else { return nil }
                group.running -= 1
                if group.running > 0 {
                    state.deviceChanges[device] = group
                    return nil
                }
                state.deviceChanges[device] = nil
                guard group.overlapped, group.mayHaveSettled,
                      let owner = state.owners[device], owner.session == deviceSession else { return nil }
                return owner
            }
            guard let pending else { return }
            let latest = await Task { [call] in await status(call) }.value
            // A replacement at the Mac also confirms the old route was
            // restored. Keep all live or ambiguous browser receipts.
            guard let latest, pending.confirmsSettled(for: latest) else { return }
            let settled = state.withLock { state in
                guard state.owners[device]?.changeID == pending.changeID else { return false }
                state.owners[device] = nil
                updateRetries(on: device, in: &state)
                return true
            }
            if settled { await onCleanup(.settled) }
        }

        try Task.checkCancellation()
        try state.withLock { state in
            guard state.allowed, !change || state.stop(for: origin) == nil else {
                throw RemoteToolRefusal(state.refusal, code: .unsupported)
            }
            if change {
                var group = state.deviceChanges[device] ?? DeviceChanges()
                group.running += 1
                if group.running > 1 { group.overlapped = true }
                if !start { group.mayHaveSettled = true }
                state.deviceChanges[device] = group
            }
        }
        if change { call.networkChange = RemoteNetworkChange() }
        let output: RemoteToolOutput
        do {
            output = try await runner.call(call)
        } catch {
            if change { await finishChange(nil) }
            throw error
        }
        if change {
            await finishChange(output)
        } else if call.tool == "network_status" || call.tool == "network_requests",
                  let status = Status.read(output), !status.capturing {
            let settled = state.withLock { state -> Bool in
                guard let current = state.owners[device], current.id == before?.id,
                      current.changeID == before?.changeID else { return false }
                state.owners[device] = status.routeResetPending == true ? current.pendingRoute() : nil
                updateRetries(on: device, in: &state)
                return current.session == deviceSession && state.owners[device] == nil
            }
            if settled { await onCleanup(.settled) }
        }
        return output
    }

    /// A clean poll can retire the receipt before a disconnect stop returns.
    /// Keep the session's wait for that task, even if there is nothing left to stop.
    func needsCleanup(_ deviceID: String, for session: UUID) -> Bool {
        state.withLock { $0.owners[deviceID]?.session == session || $0.stops[deviceID]?.session == session }
    }

    /// Stops the capture the device session `session` started on `deviceID`, once the session
    /// has ended, if it still runs: that puts the device's network settings back. What it recorded
    /// stays. Does nothing when the capture already stopped another way. `clientID` and `name` are
    /// the browser's that started it, for the activity list. Throws unless the proxy and its
    /// route are both confirmed off.
    func endCapture(
        on deviceID: String, of session: UUID, clientID: String, name: String, runner: any RemoteToolRunner
    ) async throws {
        guard let owner = try await beginCleanup(of: deviceID, for: session) else { return }
        var routeOnly = false
        defer {
            state.withLock { state in
                state.ending.remove(deviceID)
                if routeOnly, state.owners[deviceID]?.id == owner.id {
                    state.owners[deviceID] = owner.pendingRoute(afterAttempt: true)
                }
                resumeStops(on: deviceID, in: &state)
            }
        }
        func call(
            _ tool: String, _ argumentsJSON: String = "{}", cleanup: RemoteToolCall.NetworkCleanup? = nil
        ) async throws -> RemoteToolOutput {
            var request = RemoteToolCall(
                clientID: clientID, clientName: name, deviceID: deviceID, tool: tool, argumentsJSON: argumentsJSON,
                allowsNetworkCapture: true
            )
            request.networkCleanup = cleanup
            let output = try await runner.call(request)
            if output.isError { throw RemoteToolRefusal(output.text) }
            return output
        }
        func status() async throws -> Status {
            guard let status = Status.read(try await call("network_status", #"{"format":"json"}"#)) else {
                throw RemoteToolRefusal("Could not verify the device's proxy settings.")
            }
            return status
        }
        let before = try await status()
        if let cleanup = try owner.cleanup(for: before) {
            routeOnly = cleanup == .routeReset
            _ = try? await call("network_stop", cleanup: cleanup)
            let after = try await status()
            if try owner.cleanup(for: after) != nil {
                if after.capturing { throw RemoteToolRefusal("The network capture still runs.") }
                routeOnly = true
                throw RemoteToolRefusal("The device may still be using the proxy.")
            }
        }
        try state.withLock { state in
            guard let current = state.owners[deviceID], current.session == session else { return }
            guard current.id == owner.id else {
                throw RemoteToolRefusal("Network cleanup is still in progress.")
            }
            state.owners[deviceID] = nil
        }
    }

    /// A stop already in progress may finish the work or leave just a route reset.
    /// Keep the owner until cleanup finishes. A retry while a previous attempt is
    /// still running must leave the device unavailable.
    private func beginCleanup(of device: String, for session: UUID) async throws -> Owner? {
        while true {
            try Task.checkCancellation()
            let (owner, stopping) = try state.withLock { state -> (Owner?, Task<Void, Never>?) in
                guard !state.ending.contains(device) else {
                    throw RemoteToolRefusal("Network cleanup is still in progress.")
                }
                if let stop = state.stops[device] { return (nil, stop.task) }
                guard var owner = state.owners[device], owner.session == session else { return (nil, nil) }
                owner.handedOver = true
                state.owners[device] = owner
                updateRetries(on: device, in: &state)
                state.ending.insert(device)
                return (owner, nil)
            }
            guard let stopping else { return owner }
            await stopping.value
        }
    }

    /// The paired browser connected again: its captures carry on.
    func clientReturned(_ clientID: String) {
        state.withLock { $0.releases.removeValue(forKey: clientID) }?.cancel()
    }

    /// Stop this pairing's captures when the grace period expires. A start can still
    /// be waiting for its reply when the last tab closes, even without device sessions.
    func clientLeft(
        _ clientID: String, name: String, runner: any RemoteToolRunner, log: @escaping @Sendable (String) -> Void
    ) {
        state.withLock { state in
            guard state.changes[clientID] != nil || state.owners.values.contains(where: {
                $0.origins.contains { $0.clientID == clientID }
            }) else { return }
            let grace = state.grace
            state.releases[clientID]?.cancel()
            state.releases[clientID] = Task { [weak self] in
                try? await Task.sleep(for: grace)
                guard !Task.isCancelled, let self else { return }
                self.state.withLock { state in
                    guard !Task.isCancelled, state.releases.removeValue(forKey: clientID) != nil else { return }
                    state.epoch &+= 1
                    let stop = AutomaticStop(
                        epoch: state.epoch, clientID: clientID, runner: runner, clientName: { _ in name }, log: log)
                    if state.changes[clientID] != nil { state.disconnected[clientID] = stop }
                    for device in state.owners.keys { self.schedule(stop, on: device, in: &state) }
                }
            }
        }
    }

    /// Turning off either setting covers all earlier starts, including those that
    /// reach the host after a pairing has already reconnected or regained consent.
    func stopAll(
        runner: any RemoteToolRunner, clientName: @escaping @Sendable (String) -> String,
        log: @escaping @Sendable (String) -> Void
    ) {
        state.withLock { state in
            for release in state.releases.values { release.cancel() }
            state.releases.removeAll()
            state.epoch &+= 1
            let stop = AutomaticStop(
                epoch: state.epoch, clientID: nil, runner: runner, clientName: clientName, log: log)
            state.disconnected.removeAll()
            state.withdrawn = state.changes.isEmpty ? nil : stop
            for device in state.owners.keys { schedule(stop, on: device, in: &state) }
        }
    }

    /// One queued request per pairing is enough. A later change in consent covers them all.
    private func schedule(_ stop: AutomaticStop, on device: String, in state: inout State) {
        guard let owner = state.owners[device], !owner.handedOver,
              owner.candidates.contains(where: stop.covers) else { return }
        if state.stops[device] != nil || state.ending.contains(device) {
            stop.enqueue(in: &state.queued[device, default: []])
            return
        }
        state.stops[device] = (owner.session, Task {
            let message = await perform(stop, on: device, owner: owner)
            self.state.withLock { state in
                state.stops[device] = nil
                retry(stop, on: device, in: &state)
                resumeStops(on: device, in: &state)
            }
            stop.log(message)
        })
    }

    /// A pairing can leave without ending the session. Keep trying until
    /// its receipts are resolved or session cleanup takes over.
    private func retry(_ stop: AutomaticStop, on device: String, in state: inout State) {
        // A successful withdrawal may also have satisfied an earlier retry.
        defer { updateRetries(on: device, in: &state) }
        guard let owner = state.owners[device], !owner.handedOver, owner.candidates.contains(where: stop.covers) else { return }
        var next = stop
        next.retryAt = clock.now.addingTimeInterval(stop.retryDelay)
        next.retryDelay = min(stop.retryDelay * 2, 60)
        next.enqueue(in: &state.retries[device, default: []])
    }

    /// Keep one timer per device, with a separate deadline for each request.
    /// Replacing a capture must not give the new one the old pairing's backoff.
    private func updateRetries(on device: String, in state: inout State) {
        let owner = state.owners[device]
        let waiting = (state.retries[device] ?? []).filter { stop in
            guard let owner, !owner.handedOver else { return false }
            return owner.candidates.contains(where: stop.covers)
        }
        state.retries[device] = waiting.isEmpty ? nil : waiting
        let deadline = waiting.compactMap(\.retryAt).min()
        guard deadline != state.timers[device]?.deadline else { return }
        state.timers.removeValue(forKey: device)?.task.cancel()
        guard let deadline else { return }
        let timer = Task { [weak self, clock] in
            do { try await clock.sleep(until: deadline) } catch { return }
            guard let self else { return }
            self.state.withLock { state in
                guard !Task.isCancelled else { return }
                state.timers[device] = nil
                let now = clock.now
                let pending = state.retries.removeValue(forKey: device) ?? []
                for stop in pending {
                    if let due = stop.retryAt, due > now {
                        state.retries[device, default: []].append(stop)
                    } else {
                        self.schedule(stop, on: device, in: &state)
                    }
                }
                self.updateRetries(on: device, in: &state)
            }
        }
        state.timers[device] = (deadline, timer)
    }

    private func resumeStops(on device: String, in state: inout State) {
        let waiting = state.queued.removeValue(forKey: device) ?? []
        for stop in waiting { schedule(stop, on: device, in: &state) }
    }

    private func perform(_ stop: AutomaticStop, on device: String, owner: Owner) async -> String {
        var covered: [Cleanup: Origin] = [:]
        for candidate in owner.candidates {
            covered[candidate.key] = stop.origin(for: candidate)
        }
        guard let first = covered.first else { return "The browser's capture already stopped." }
        func request(_ tool: String, origin: Origin) -> RemoteToolCall {
            RemoteToolCall(
                clientID: origin.clientID, clientName: stop.clientName(origin.clientID), deviceID: device,
                tool: tool, argumentsJSON: tool == "network_status" ? #"{"format":"json"}"# : "{}",
                allowsNetworkCapture: true)
        }
        func status() async throws -> Status {
            let result = try await stop.runner.call(request("network_status", origin: first.value))
            guard let status = Status.read(result) else {
                throw RemoteToolRefusal("Could not verify the device's proxy settings.")
            }
            return status
        }
        do {
            // Resolve ambiguous receipts against the live id. A stop for a different
            // pairing must never include this one, even in the same Fleet session.
            let cleanup: Cleanup?
            if owner.candidates.count == 1 && first.key != .routeReset {
                cleanup = first.key
            } else {
                // A different pairing can keep a managed session open.
                // Resolve the live receipt even after a missed status reply.
                let current: Status
                do { current = try await status() }
                catch { current = try await status() }
                // A poll or explicit operation may have resolved the receipts
                // during this read. The retry will use that newer snapshot.
                guard state.withLock({ $0.owners[device]?.id == owner.id }) else {
                    return "Network capture changed during cleanup."
                }
                cleanup = try owner.cleanup(for: current)
            }
            var stopped = false
            var remaining: [Cleanup: Candidate] = [:]
            if let cleanup {
                if let origin = covered[cleanup] ?? (cleanup == .routeReset ? first.value : nil) {
                    // A pending reset is for an idle proxy. The service checks
                    // this again under its lock before touching the route.
                    var call = request("network_stop", origin: origin)
                    call.networkCleanup = cleanup
                    let output = try await stop.runner.call(call)
                    guard !output.isError else { throw RemoteToolRefusal("Network cleanup failed.") }
                    stopped = true
                } else {
                    // Status identified the one live capture as another pairing's.
                    // Keep that receipt alone. Older ids cannot become live again.
                    remaining[cleanup] = owner.candidates[cleanup]
                }
            }
            state.withLock { state in
                guard state.owners[device]?.id == owner.id else { return }
                state.owners[device] = remaining.isEmpty ? nil : Owner(session: owner.session, candidates: remaining)
            }
            return stopped ? "Stopped the browser's network capture." : "The browser's capture already stopped."
        } catch {
            // The recorder may have stopped before the route reset failed. Keep
            // the receipt for a later handover, and never stop a replacement.
            if let now = try? await status(), !now.capturing {
                let clean = state.withLock { state -> Bool in
                    guard state.owners[device]?.id == owner.id else { return false }
                    if now.routeResetPending == false {
                        state.owners[device] = nil
                        return true
                    }
                    state.owners[device] = owner.pendingRoute()
                    return false
                }
                if clean { return "The browser's capture already stopped." }
            }
            return "Could not stop the browser's network capture."
        }
    }
}
#endif
