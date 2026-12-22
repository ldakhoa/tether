import Foundation
import TetherCore

/// Who starts a device: a person's start goes ahead of an agent's.
public enum StartRequester: Sendable, Hashable {
    case person
    case agent
}

/// Why a start waits.
public enum StartWaitReason: String, Sendable, Hashable {
    /// Another device is starting on the Mac.
    case anotherStarting = "another_starting"
    /// The Mac is critically short of memory.
    case lowMemory = "low_memory"
    /// The Mac runs as many devices as it may, or its memory budget is used up. The raw values
    /// are those of `StartLimit`.
    case iosLimit = "ios_limit"
    case androidLimit = "android_limit"
    case runningLimit = "running_limit"
    case memoryBudget = "memory_budget"

    /// Whether the person who runs this Mac set the limit. Nobody's start goes past it.
    public var isLimit: Bool { self != .anotherStarting && self != .lowMemory }

    /// Whether a start waiting for this keeps a start on another platform from going first: a
    /// full simulator limit does not hold up an emulator.
    func holdsUp(emulator: Bool) -> Bool {
        switch self {
        case .iosLimit: !emulator
        case .androidLimit: emulator
        default: true
        }
    }
}

enum StartRefusal {
    case limit(StartWaitReason)
    /// The boot could not be recorded for cleanup after a crash.
    case storage
}

/// A device whose start waits for its turn.
public struct StartWait: Hashable, Sendable {
    public let reason: StartWaitReason
    /// When it goes ahead anyway (a person's) or gives up (an agent's).
    public let until: Date
}

/// The answer to a start.
public enum StartAnswer: Sendable, Hashable {
    /// It may start now; `note` says how long it waited, for an agent's answer.
    case go(note: String?)
    /// It may not.
    case refused(String)
}

struct ActiveStart {
    let requiresCleanup: Bool
    let deadline: Date
    let owner: String?
    let browser: UUID?
    let sessionID: UUID?
    /// The Mac's place for the device while it starts.
    let place: UUID
}

struct WaitingStart {
    let deviceID: String
    let by: StartRequester
    let order: UInt64
    let until: Date
    var reason: StartWaitReason?

    /// Whether `other` goes before this one: people before agents, then first come first served.
    func isBehind(_ other: WaitingStart) -> Bool {
        if other.by != by { return other.by == .person }
        return other.order < order
    }
}

/// Starting devices takes turns on a Mac that keeps sessions: one device starts at a time, or as
/// many as the Mac allows, so the next boot waits for one of them; a person's start goes ahead of
/// an agent's; and while memory is critically short (95% in use), a start waits for some to free
/// up. A person's start waits at most a minute and then goes ahead anyway; an agent's waits at
/// most 30 seconds and is then refused, so that a tool call never outlasts the agent's own time
/// limit. A start also waits while one of the Mac's own limits on what runs has no place left. Those hold for everyone:
/// when the wait is over a person's start is refused as well.
///
/// Before an agent starts a device, the agents' cap is checked: devices the agents started and
/// still hold, each counting what the Mac says (an Android emulator as two unless it says
/// otherwise). Only devices held by the local agent for more than a minute without a call can be
/// freed, longest idle first. Fleet leases count towards the cap until released or expired.
extension DeviceSessions {
    /// How often a waiting start looks again (memory may free up without anything saying so).
    static let startRecheck: TimeInterval = 2

    private static let storageFailure = "The Mac could not record this start. Check Fleet storage before retrying."

    public func beginFlowStart(
        _ deviceID: String, owner: String, restart: Bool = false, current: @Sendable () -> Bool = { true }
    ) -> FleetAgentAccess {
        expireDueAgent(deviceID)
        if current(), stoppedRefusal(deviceID, agent: .agent(name: owner)) != nil { return .refused(SessionWording.deviceStopped) }
        guard current(), !Task.isCancelled, registrationCurrent(deviceID), holds[deviceID]?.holder == .agent(name: owner),
              let device = devices[deviceID], !device.isReal else {
            return .refused("The agent needs control of this virtual device.")
        }
        lapseStarts()
        if let refusal = cleanupRefusal(deviceID) {
            return .refused(SessionWording.refusal(refusal, deviceName: device.name, canTakeOver: false, now: clock.now))
        }
        switch startBlocker(deviceID, ahead: Array(waitingStarts.values), countsItself: true) {
        case .anotherStarting: return .anotherStarting
        case .lowMemory: return .lowMemory
        case let limit?: return .limit(limit)
        case nil: break
        }
        if restart, device.isEmulator { return .refused(Self.emulatorRestartRefusal) }
        guard device.isRunning == restart, !device.isStarting else {
            return .refused("The device state changed before the start.")
        }
        guard overload() == nil else { return .load }
        // Resource probes can outlast a lease. Check again before evicting
        // another idle device or persisting a boot marker.
        guard expireDueAgent(deviceID) == nil else { return .refused("The agent session expired.") }
        guard case .available(let freeing) = agentCapacity(starting: deviceID) else { return .capacity }
        // The registry can be locked during maintenance. Revalidate after it returns.
        guard registrationCurrent(deviceID), current(), !Task.isCancelled else {
            return .refused("The start was cancelled.")
        }
        guard expireDueAgent(deviceID) == nil else { return .refused("The agent session expired.") }
        switch recordStart(deviceID, owner: owner) {
        case .limit(let limit): return .limit(limit)
        case .storage: return .refused(Self.storageFailure)
        case nil: break
        }
        freeIdleDevices(freeing)
        return .granted
    }

    /// Why a flow, or any agent on a Mac reserved for agents, cannot restart an Android emulator.
    public static let emulatorRestartRefusal =
        "Only a simulator can be restarted this way; shut the Android emulator down and start it again. Nothing was restarted."

    /// Whether `deviceID` runs now, as the sessions last heard.
    public func isRunning(_ deviceID: String) -> Bool { devices[deviceID]?.isRunning == true }

    /// The sentence an agent's start (or restart) of `deviceID` would be refused with now, or nil
    /// when it may go ahead as far as can be told without taking a turn. Checked before a question
    /// is put to a person, so nobody is asked about a restart the Mac would refuse anyway; it holds
    /// nothing, so the turn itself is taken only once they have answered.
    public func agentStartRefusal(_ deviceID: String, owner: String, restart: Bool) -> String? {
        expireDueAgent(deviceID)
        if stoppedRefusal(deviceID, agent: .agent(name: owner)) != nil { return SessionWording.deviceStopped }
        guard registrationCurrent(deviceID), holds[deviceID]?.holder == .agent(name: owner),
              let device = devices[deviceID], !device.isReal else {
            return "The agent needs control of this virtual device."
        }
        if let refusal = cleanupRefusal(deviceID) {
            return SessionWording.refusal(refusal, deviceName: device.name, canTakeOver: false, now: clock.now)
        }
        // An ordinary Mac takes its turn in `beginStart`, which waits rather than refuses.
        guard fleetAgentsOnly else { return nil }
        if restart, device.isEmulator { return Self.emulatorRestartRefusal }
        guard device.isRunning == restart, !device.isStarting else {
            return "The device state changed before the start."
        }
        return nil
    }

    /// Waits for the Mac's turn to start `deviceID`. Every `.go` must be followed by
    /// `endStart(_:)` once the device has started or failed to.
    public func beginStart(
        _ deviceID: String, by requester: StartRequester, owner: String? = nil,
        current: @Sendable () -> Bool = { true }
    ) async -> StartAnswer {
        if fleetAgentsOnly { return .refused("This Mac is reserved for Fleet automation.") }
        // A local call has no Fleet owner. Never infer one from whoever took
        // the device between the caller's access check and this actor turn.
        let hold = holds[deviceID]
        if requester == .agent {
            if current(), stoppedRefusal(deviceID, agent: .agent(name: owner)) != nil { return .refused(SessionWording.deviceStopped) }
            guard hold?.holder == .agent(name: owner), current() else {
                return .refused("The agent session changed before the start.")
            }
        }
        let sessionID = hold?.sessionID
        let answer = await turnToStart(deviceID, by: requester, owner: owner, current: current)
        if requester == .agent, case .refused = answer, sessionID == holds[deviceID]?.sessionID {
            freeAfterRefusedStart(deviceID)
        }
        return answer
    }

    func beginBrowserStart(_ deviceID: String, connection: UUID, grant: SessionAccessGrant?) async -> StartAnswer {
        guard !fleetAgentsOnly, let grant, grant.isValid, currentAccess(connection, deviceID) === grant else {
            return .refused("The session changed before the start.")
        }
        return await turnToStart(deviceID, by: .person, browser: (connection, grant))
    }

    private func turnToStart(
        _ deviceID: String, by requester: StartRequester, owner: String? = nil,
        current: @Sendable () -> Bool = { true }, browser: (connection: UUID, grant: SessionAccessGrant)? = nil
    ) async -> StartAnswer {
        let sessionID = holds[deviceID]?.sessionID
        if let refusal = cleanupRefusal(deviceID) {
            return .refused(SessionWording.refusal(refusal, deviceName: name(of: deviceID), canTakeOver: false, now: clock.now))
        }
        if requester == .agent, case .refused(let refusal) = agentCapacity(starting: deviceID) {
            return .refused(refusal)
        }
        let since = clock.now
        let longest = requester == .person ? SessionAdmission.personStartWait : SessionAdmission.agentStartWait
        let deadline = since.addingTimeInterval(longest)
        startSequence += 1
        let id = UUID()
        waitingStarts[id] = WaitingStart(deviceID: deviceID, by: requester, order: startSequence, until: deadline)
        var waitedFor: StartWaitReason?
        while let waiting = waitingStarts[id] {
            guard current(), !Task.isCancelled, holds[deviceID]?.sessionID == sessionID else {
                waitingStarts[id] = nil
                publishWaits()
                return .refused("The start was cancelled.")
            }
            lapseStarts()
            let now = clock.now
            guard let reason = blocker(for: id) else { break }
            waitedFor = reason
            guard now < waiting.until else {
                waitingStarts[id] = nil
                publishWaits()
                // A person goes ahead of a slow start or short memory. A limit still holds:
                // taking the place below refuses the start while it is reached.
                if requester == .agent { return .refused(SessionWording.startGaveUp(reason)) }
                break
            }
            waitingStarts[id]?.reason = reason
            publishWaits()
            do {
                try await clock.sleep(until: min(waiting.until, now.addingTimeInterval(Self.startRecheck)))
            } catch {
                waitingStarts[id] = nil
                publishWaits()
                return .refused("The start was cancelled.")
            }
        }
        waitingStarts[id] = nil
        if requester == .agent { expireDueAgent(deviceID) }
        // A person may bypass the wait for a different device, but must never
        // replace a boot whose callback still owns cleanup on this one.
        guard !Task.isCancelled, registrationCurrent(deviceID), cleanupRefusal(deviceID) == nil, activeStarts[deviceID]?.requiresCleanup != true,
              holds[deviceID]?.sessionID == sessionID else {
            publishWaits()
            return .refused("The session changed while waiting to start this device.")
        }
        if let browser, !browser.grant.isValid || currentAccess(browser.connection, deviceID) !== browser.grant {
            publishWaits()
            return .refused("The session changed while waiting to start this device.")
        }
        // A queued start may have lost its place under the cap, or an idle
        // owner may have resumed. Plan again without ending any sessions.
        let freeing: [String]
        switch requester == .agent ? agentCapacity(starting: deviceID) : .available([]) {
        case .refused(let reason):
            publishWaits()
            return .refused(reason)
        case .available(let devices):
            freeing = devices
        }
        guard current(), !Task.isCancelled, requester != .agent || expireDueAgent(deviceID) == nil else {
            publishWaits()
            return .refused("The session changed while waiting to start this device.")
        }
        // The blocker can clear during sleep, or a registration check can
        // outlast the wait. Refuse before recording a boot or evicting anyone.
        if requester == .agent, clock.now >= deadline {
            publishWaits()
            return .refused("The wait to start this device expired. Nothing was started. Try again.")
        }
        if let refusal = recordStart(deviceID, owner: owner, browser: browser?.connection) {
            publishWaits()
            return switch refusal {
            case .limit(let limit): .refused(SessionWording.startGaveUp(limit))
            case .storage: .refused(Self.storageFailure)
            }
        }
        freeIdleDevices(freeing)
        publishWaits()
        let waited = clock.now.timeIntervalSince(since)
        guard let waitedFor, waited >= 1, requester == .agent else { return .go(note: nil) }
        return .go(note: SessionWording.startWaited(waited, waitedFor))
    }

    /// An agent's start was refused. A device the agents took while it was off, and that is still
    /// off, is of no use to them, so it goes back to people at once rather than after the agents'
    /// grace period. A device they held while it ran (one they restart or erase) stays theirs.
    private func freeAfterRefusedStart(_ deviceID: String) {
        guard let hold = holds[deviceID], hold.holder.isAgent, hold.offWhenTaken, !hold.startedDevice,
              !hold.awaitingRunning, devices[deviceID]?.isRunning != true else { return }
        end(deviceID, reason: nil)
        settle()
    }

    /// The start of `deviceID` is over, done or failed: the next one may go.
    public func endStart(_ deviceID: String, owner: String? = nil) {
        finishStart(deviceID, owner: owner, browser: nil)
    }

    func endBrowserStart(_ deviceID: String, connection: UUID) {
        finishStart(deviceID, owner: nil, browser: connection)
    }

    private func finishStart(_ deviceID: String, owner: String?, browser: UUID?) {
        guard let start = activeStarts[deviceID], start.owner == owner, start.browser == browser else { return }
        // After sleep, a callback can reach the actor before the expiry task.
        if start.requiresCleanup && clock.now >= start.deadline {
            expireFleetStart(deviceID)
        } else {
            // Completion does not distinguish failure from a running guest whose
            // registry update is still pending. Keep its weight on the original hold.
            if let hold = holds[deviceID], hold.sessionID == start.sessionID, hold.holder.isAgent,
               hold.offWhenTaken, devices[deviceID]?.isRunning == false {
                holds[deviceID]?.awaitingRunning = true
            }
            forgetStart(deviceID)
            finishReleasedStart(deviceID)
        }
        publishWaits()
    }

    /// The devices waiting for their turn to start, by device.
    public func startWaits() -> [String: StartWait] {
        publishedWaits
    }

    /// The waiting starts now and after every change.
    public func startWaitUpdates() -> AsyncStream<[String: StartWait]> {
        let (stream, continuation) = AsyncStream<[String: StartWait]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let id = UUID()
        waitObservers[id] = continuation
        continuation.yield(publishedWaits)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeWaitObserver(id) }
        }
        return stream
    }

    private func removeWaitObserver(_ id: UUID) {
        waitObservers[id] = nil
    }

    /// What keeps the waiting start `id` from going now, if anything.
    private func blocker(for id: UUID) -> StartWaitReason? {
        guard let me = waitingStarts[id] else { return nil }
        let ahead = waitingStarts.filter { $0.key != id && me.isBehind($0.value) }.map(\.value)
        return startBlocker(me.deviceID, ahead: ahead, countsItself: false)
    }

    /// `countsItself`: whether a boot of this very device that the list shows counts as another.
    private func startBlocker(_ deviceID: String, ahead: [WaitingStart], countsItself: Bool) -> StartWaitReason? {
        if let limit = admission.places.limit(deviceID) { return limit }
        let isEmulator = devices[deviceID]?.isEmulator == true
        let holding = ahead.filter { $0.reason?.holdsUp(emulator: isEmulator) ?? true }
        let starting = Set(activeStarts.keys)
            .union(devices.values.filter { $0.isStarting && (countsItself || $0.id != deviceID) }.map(\.id))
        if starting.count + holding.count >= max(1, admission.places.startsAtOnce) {
            // The first in line may need more room than this one. Say what it waits for.
            if starting.isEmpty, let limit = holding.compactMap(\.reason).first(where: \.isLimit) { return limit }
            return .anotherStarting
        }
        if let load = admission.readings(), load.memoryPercent >= SessionAdmission.criticalMemoryPercent {
            return .lowMemory
        }
        return nil
    }

    /// Forgets starts nobody said were over.
    private func lapseStarts() {
        let now = clock.now
        let lapsed = activeStarts.filter { $0.value.deadline <= now }
        for (deviceID, start) in lapsed {
            if start.requiresCleanup {
                expireFleetStart(deviceID)
            } else {
                forgetStart(deviceID)
            }
        }
    }

    private func publishWaits() {
        var waits: [String: StartWait] = [:]
        for waiting in waitingStarts.values {
            guard let reason = waiting.reason else { continue }
            waits[waiting.deviceID] = StartWait(reason: reason, until: waiting.until)
        }
        guard waits != publishedWaits else { return }
        publishedWaits = waits
        for observer in waitObservers.values { observer.yield(waits) }
    }

    // MARK: The agents' cap

    private enum AgentCapacity {
        case available([String])
        case refused(String)
    }

    /// Plan evictions without touching idle owners until the new boot is journaled.
    private func agentCapacity(starting deviceID: String) -> AgentCapacity {
        guard devices[deviceID]?.isRunning != true else { return .available([]) }
        let cap = admission.agentCap * 4
        let kept = agentsDevices(except: deviceID)
        let keptWeight = kept.reduce(0) { $0 + weight(of: $1.key) }
        let adding = weight(of: deviceID)
        var used = keptWeight + adding
        guard used > cap else { return .available([]) }
        // Frees the devices idle longest, but only if that makes enough room: a start that would
        // be refused anyway shuts nothing down.
        let now = clock.now
        // A missed heartbeat does not end a named Fleet lease. Only the local
        // agent uses the shorter idle threshold for making room.
        let idle = kept
            .filter { id, hold in
                // A spectator can be active even when the local agent is idle.
                // Use current visibility, since a cached view grant may outlive a stream.
                hold.holder == .anAgent && !connections.values.contains { $0.shows(id) }
            }
            .map { (id: $0.key, lastCall: $0.value.lastCall ?? $0.value.since) }
            .filter { now.timeIntervalSince($0.lastCall) > SessionAdmission.agentIdleBeforeFreeing }
            .sorted { $0.lastCall < $1.lastCall }
        var freeing: [String] = []
        for device in idle where used > cap {
            freeing.append(device.id)
            used -= weight(of: device.id)
        }
        guard used <= cap else {
            return .refused(SessionWording.agentCap(
                devices: kept.count, weight: keptWeight, adding: adding, cap: admission.agentCap, note: admission.places.weightNote))
        }
        return .available(freeing)
    }

    private func freeIdleDevices(_ freeing: [String]) {
        guard !freeing.isEmpty else { return }
        for id in freeing {
            // The agents started it, so it is shut down when it is freed.
            holds[id]?.startedDevice = true
            end(id, reason: nil)
        }
        settle()
    }

    /// Devices an agent took cold and still holds, including boots awaiting inventory.
    private func agentsDevices(except deviceID: String) -> [(key: String, value: Hold)] {
        holds
            .filter { id, hold in
                id != deviceID && hold.holder.isAgent && hold.offWhenTaken
                    && (hold.awaitingRunning || devices[id]?.isRunning == true)
            }
            .sorted { $0.key < $1.key }
    }

    /// In quarters of a device.
    private func weight(of deviceID: String) -> Int {
        admission.places.weight(deviceID) ?? (devices[deviceID]?.isEmulator == true ? 8 : 4)
    }

    /// How much runs on this Mac, with what the agents keep started. Nil without a registry.
    public func capacityReport() -> MacCapacityReport? {
        guard let report = admission.places.report?() else { return nil }
        let kept = agentsDevices(except: "")
        let emulators = kept.count { devices[$0.key]?.isEmulator == true }
        // A device the local agent left idle may be freed for the next start. A Fleet lease never is.
        let fixed = kept.filter { $0.value.holder != .anAgent }
        func count(_ rows: [(key: String, value: Hold)]) -> Int { rows.reduce(0) { $0 + weight(of: $1.key) } }
        return MacCapacityReport(
            places: report.places, weights: report.weights,
            agents: .init(
                simulators: kept.count - emulators, emulators: emulators, held: count(kept),
                limit: admission.agentCap * 4, fixed: count(fixed)),
            startSeconds: Int(startLimit.rounded(.up)))
    }
}
