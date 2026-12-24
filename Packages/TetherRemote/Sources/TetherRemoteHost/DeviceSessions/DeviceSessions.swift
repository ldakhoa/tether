import Foundation
import Synchronization
import TetherCore

public enum SessionDeviceScope: Sendable {
    case full
    case screenAndInput
    case unavailable
}

/// The access a session lets a stream, an input or a tool call in with. Revoking it ends that
/// access at once, for everything let in with it.
///
/// A revocation can carry the sentence the person is told: the handlers run after it is stored,
/// so whatever ends a stream when the grant is revoked reads the same sentence as the message
/// that tells the person why, whichever of the two reaches the stream first.
final class SessionAccessGrant: Sendable {
    private typealias Handler = @Sendable () -> Void
    private struct State {
        /// Nil once revoked.
        var handlers: [UUID: Handler]? = [:]
        var reason: String?
    }
    private let state = Mutex(State())

    private let current: @Sendable () -> Bool

    init(current: @escaping @Sendable () -> Bool = { true }) {
        self.current = current
    }

    var isValid: Bool { current() && state.withLock { $0.handlers != nil } }

    /// Why the grant was revoked, as the person is told: nil while it is valid, and after a
    /// revocation that gave no sentence of its own.
    var revocationReason: String? { state.withLock { $0.reason } }

    /// Ends the access. The first revocation's `reason` is kept; a later one changes nothing.
    func revoke(reason: String? = nil) {
        let callbacks = state.withLock { state in
            guard let handlers = state.handlers else { return [UUID: Handler]() }
            state.handlers = nil
            state.reason = reason
            return handlers
        }
        for callback in callbacks.values { callback() }
    }

    func whenRevoked(_ id: UUID, perform: @escaping @Sendable () -> Void) {
        let registered = state.withLock { state in
            guard state.handlers != nil, current() else { return false }
            state.handlers?[id] = perform
            return true
        }
        if !registered { perform() }
    }

    func removeHandler(_ id: UUID) { state.withLock { $0.handlers?[id] = nil } }

    func whileValid(_ send: () -> Void) {
        state.withLock { state in
            if state.handlers != nil, current() { send() }
        }
    }
}

/// One person per device: who holds each device the Mac serves, and for how long.
///
/// A session starts when a holder opens a free device: a person by showing it, streaming it or
/// sending it anything, an agent by a tool call on it. It lasts while one of the person's
/// connections shows the device. When the last one stops showing it (the tab closed, the page
/// reloaded, the network dropped), the session waits for the grace period: coming back within it,
/// from any browser of the same person, resumes it; when it runs out, the session ends. While a
/// session waits, someone else may take the device over; its person is told who, and when, once
/// they are back. An agent's session ends after the grace period with no tool call, or when the
/// agent lets the device go.
///
/// Someone else's device is not shown: no stream, no screenshot, no input, no tool calls. A
/// device an agent drives may be watched by anyone, and a person may take control of it, after
/// which the agent's calls on it are refused until that person's session ends.
///
/// A device that was off when it was taken, and started while it was held, is shut down when it
/// becomes free again. A device that was already running is left running, also when it was
/// restarted or erased while it was held, and a real device is never turned off.
///
/// A Mac that is too busy hands out no free device: over the load limit (a share of processor or
/// memory use), a new session is refused and the holders keep theirs. Starting devices takes turns:
/// one device starts at a time, a person's start goes ahead of an agent's, and the devices agents
/// start count against a cap (see `DeviceSessions+Admission.swift` and `+Starts.swift`).
///
/// The grace period runs on a `SessionClock`, so tests move time by hand.
public actor DeviceSessions {
    /// Five minutes.
    public static let defaultGrace: TimeInterval = 300

    struct Hold {
        var sessionID = UUID() { didSet { useID = UUID() } }
        /// Names the session where its own id must not go, since that one can resume it.
        var useID = UUID()
        // Public to paired spectators, never usable as a member resume link.
        var takeoverID = UUID()
        var offer: UUID? {
            holder.isAgent || (waitingUntil != nil && !awaitingHandoff) ? takeoverID : nil
        }
        var awaitingHandoff = false
        var confirmed = false
        var confirmationDeadline: Date?
        var installation: String?
        var installationEvent: UInt64 = 0
        var holder: SessionHolder
        var accessGrant: SessionAccessGrant
        // In-flight screenshots and stream starts must stop for a removed
        // observer without interrupting the agent or other observers.
        var observers: [UUID: SessionAccessGrant] = [:]
        var since: Date
        /// When the cleanup after the session before this one was done: what the device did until
        /// then can still be the last holder's doing.
        var cleanedUpAt: Date?
        /// Set while no connection of the person shows the device: when the session ends.
        var waitingUntil: Date?
        /// When an agent's session ends without another tool call.
        var agentDeadline: Date?
        /// Taken while off, with no outside boot observed before this hold started it.
        /// A developer's running guest stays warm through restarts and handoffs.
        var offWhenTaken = false
        /// A running transition was observed for a device this hold started.
        var startedDevice = false
        /// Count a completed cold start until the registry observes it running or the hold ends.
        var awaitingRunning = false
        // Keep the same marker from Fleet boot admission through cold release.
        var bootMarker: SessionShutdownStore.Marker?
        /// An agent's latest tool call on the device.
        var lastCall: Date?
        /// A fleet agent's: its hub asks for every step.
        var leased = false
        /// The device of a fleet agent's hold stopped by itself: see `lose(_:)`.
        var deviceStopped = false
        /// A real device that went out of reach a moment ago.
        var missing: DeviceStop?
        /// The calls under way and what to stop when the session ends: see `DeviceSessions+Work.swift`.
        var work = SessionWork()

        func isExpired(at now: Date) -> Bool {
            if let deadline = confirmationDeadline, deadline <= now { return true }
            if let deadline = waitingUntil, deadline <= now { return true }
            if let deadline = agentDeadline, deadline <= now { return true }
            return false
        }

        func state(for deviceID: String) -> DeviceSessionState {
            DeviceSessionState(sessionID: sessionID, takeoverID: offer, installation: installation,
                               installationEvent: installation == nil ? nil : installationEvent, deviceID: deviceID,
                               holder: holder, since: since, waitingUntil: waitingUntil)
        }
    }

    struct Connection {
        let person: SessionPerson
        let listener: SessionListener
        /// The devices the client says it shows (protocol version 10).
        var shown: Set<String> = []
        /// Shown automatically. Only a later explicit open can take one when it is free.
        var previews: Set<String> = []
        /// The devices the client opened by a stream or a message, until it shows another set or
        /// stops the stream. All an older client has.
        var touched: Set<String> = []
        var resumed: (device: String, session: UUID)?

        func accepts(_ deviceID: String, hold: Hold?, now: Date) -> Bool {
            // A normal tab or spectator can arrive after wake before the expiry timer.
            // It must not clear a due deadline or inherit the old device's cleanup.
            if let hold, hold.isExpired(at: now) { return false }
            guard let resumed, resumed.device == deviceID else { return true }
            return hold?.sessionID == resumed.session && hold?.holder.key == person.key
        }

        func shows(_ deviceID: String) -> Bool { shown.contains(deviceID) || touched.contains(deviceID) }
    }

    /// The time sessions run on.
    public nonisolated let clock: any SessionClock
    let shutDown: @Sendable (String) async throws -> Void
    public nonisolated let fleetAgentsOnly: Bool
    /// How long a hub may have to wait for a start on this Mac.
    public nonisolated let startLimit: TimeInterval
    public nonisolated var fleetSingleUse: Bool { afterSingleUse != nil }
    private nonisolated let afterSingleUse: (@Sendable () -> Void)?
    /// Only a granted lease can justify replacing a retired single-use worker.
    public private(set) var workerClaimed = false
    private var spent = false
    private var unusedDeadline: Date?
    nonisolated let deviceScope: @Sendable (String) -> SessionDeviceScope
    /// How long a session waits for its person, and how long an agent's lasts without a call.
    public private(set) var grace: TimeInterval
    private var disconnectGrace: TimeInterval?
    var requiresConfirmation = false
    var confirmationWaiters: [UUID: AsyncStream<Void>.Continuation] = [:]
    private var fleetMembers: Set<String>?
    private var administrators: Set<String> = []
    private var membershipCurrent: @Sendable () -> Bool = { false }
    var holds: [String: Hold] = [:]
    var connections: [UUID: Connection] = [:]
    var devices: [String: SessionDevice] = [:]
    struct RegistryTarget: Sendable {
        let device: SessionDevice
        let token: UUID
        let current: @Sendable () -> Bool
        let stop: @Sendable () async throws -> Void
    }
    private var registryTargets: [String: RegistryTarget]?
    /// What decides whether the Mac hands out a free device and lets devices start: see
    /// `DeviceSessions+Admission.swift`.
    var admission: SessionAdmission
    /// The starts under way, by device, and the ones waiting for their turn.
    var activeStarts: [String: ActiveStart] = [:]
    var waitingStarts: [UUID: WaitingStart] = [:]
    var startSequence: UInt64 = 0
    var publishedWaits: [String: StartWait] = [:]
    var waitObservers: [UUID: AsyncStream<[String: StartWait]>.Continuation] = [:]
    /// Notices for people who were not connected when their session ended, by person.
    private var pendingNotices: [String: [SessionNotice]] = [:]
    private var published: [DeviceSessionState] = []
    private var observers: [UUID: AsyncStream<[DeviceSessionState]>.Continuation] = [:]
    private var timer: Task<Void, Never>?
    private var timerDeadline: Date?
    var shutdowns: [String: Task<Void, Never>] = [:]
    private let shutdownStore: SessionShutdownStore?
    var failedShutdowns: Set<String> = []
    /// What `DeviceSessions+Reports.swift` told about cleanups: the devices that are not clean
    /// yet, and those that wait for a person.
    var failingCleanups: Set<String> = []
    var abandonedCleanups: Set<String> = []
    var reportObservers: [UUID: AsyncStream<DeviceReport>.Continuation] = [:]
    var reportsEnded = false
    /// The stops these sessions asked for that the registry has not told of yet, and since when.
    var untoldStops: [String: Date] = [:]
    /// Whether `endAll` ran: what the registry says is no longer followed.
    var isEnding = false
    /// The cleanups under way that `DeviceSessions+Reports.swift` tells of when they take long.
    var stallWatches: [String: Task<Void, Never>] = [:]
    var stallLimit: Duration = BootWatch.usualCleanup
    // Whether this session took the device cold. A restart of a developer's
    // already-running simulator must leave it powered on.
    private var releasedStarts: [String: (cold: Bool, marker: SessionShutdownStore.Marker?)] = [:]
    /// The cleanups after sessions that ended, by device: see `DeviceSessions+Work.swift`.
    var drains: [String: SessionDrain] = [:]
    /// Devices whose cleanup failed or did not finish, with the cleanups to try again: see
    /// `retryFailedCleanups(of:)`. Each item tracks whether a retry trigger already covers it,
    /// and the device timer carries its generation ID in `FailedCleanup`.
    var failedCleanups: [String: FailedCleanup] = [:]
    /// Calls that outlived the wait after their session ended, by device: see
    /// `DeviceSessions+Work.swift`.
    var lateWork: [String: LateWork] = [:]
    /// Devices an earlier manager (of a fleet connection that was replaced) still cleans up
    /// after: see `holdBack(_:cleanedUpBy:)`.
    var heldBack: Set<String> = []
    /// Devices nobody uses that the Mac shuts down or deletes now: see `DeviceSessions+Idle.swift`.
    var idling: Set<String> = []
    var unwantedAtHub: Set<String> = []
    /// The people who watched an agent's session that ended with nobody taking the device, by
    /// device, then by connection: the person, and the access they watch with. They watch on
    /// until someone takes the device (`newHold`).
    private var formerWatchers: [String: [UUID: (person: String, grant: SessionAccessGrant)]] = [:]

    /// `closing`: asked by what closed the device itself.
    func cleanupRefusal(_ deviceID: String, closing: Bool = false) -> SessionRefusal? {
        if drains[deviceID] != nil { return .cleaningUp }
        if failedCleanups[deviceID] != nil || lateWork[deviceID] != nil || heldBack.contains(deviceID) { return .cleanupFailed }
        if shutdowns[deviceID] != nil || (!closing && idling.contains(deviceID)) { return .shuttingDown }
        if failedShutdowns.contains(deviceID) { return .shutdownFailed }
        if holds[deviceID] == nil, devices[deviceID]?.isReal != true, shutdownStore?.pending(deviceID) == true {
            return .shutdownFailed
        }
        return nil
    }

    var following: Task<Void, Never>?

    /// `shutDown` turns a simulator or emulator off when its session ends; it runs in a task of
    /// its own, so a slow shutdown holds up nothing else. `admission` sets the load limit, the
    /// readings it is checked against and the agents' cap; by default no reading is ever taken, so
    /// nothing is refused for load.
    public init(
        grace: TimeInterval = defaultGrace,
        clock: any SessionClock = SystemSessionClock(),
        fleetAgentsOnly: Bool = false,
        afterSingleUse: (@Sendable () -> Void)? = nil,
        admission: SessionAdmission = SessionAdmission(),
        shutdownStore: SessionShutdownStore? = nil,
        deviceScope: @escaping @Sendable (String) -> SessionDeviceScope = { _ in .full },
        shutDown: @escaping @Sendable (String) async throws -> Void
    ) {
        self.grace = max(0, grace)
        self.clock = clock
        self.admission = admission
        startLimit = admission.fleetStartLimit
        self.deviceScope = deviceScope
        self.shutDown = shutDown
        self.shutdownStore = shutdownStore
        self.fleetAgentsOnly = fleetAgentsOnly || afterSingleUse != nil
        self.afterSingleUse = afterSingleUse
    }

    // MARK: What everyone sees

    /// Every device with a holder. A device without a holder may still be shutting down.
    public func states() -> [DeviceSessionState] {
        holds.map { $0.value.state(for: $0.key) }.sorted { $0.deviceID < $1.deviceID }
    }

    /// A spent worker is never available, even after successful shutdown.
    /// Snapshot retirement alongside holds so release cannot look like fresh capacity.
    public func fleetInventory() -> (held: [DeviceSessionState], unavailable: [String: String], retiring: Bool) {
        var unavailable: [String: String] = [:]
        for id in failedShutdowns.union(shutdowns.keys).union(failedCleanups.keys).union(drains.keys).union(lateWork.keys).union(heldBack).union(idling) {
            guard let refusal = cleanupRefusal(id) else { continue }
            unavailable[id] = SessionWording.refusal(refusal, deviceName: name(of: id), canTakeOver: false, now: clock.now)
        }
        return (states(), unavailable, spent)
    }

    public func state(of deviceID: String) -> DeviceSessionState? {
        holds[deviceID]?.state(for: deviceID)
    }

    func installSession(_ connection: UUID, _ deviceID: String) -> UUID? {
        guard connections[connection]?.person.memberID != nil, currentAccess(connection, deviceID) != nil else { return nil }
        return holds[deviceID]?.sessionID
    }

    func installed(_ installation: String?, deviceID: String, sessionID: UUID) {
        guard let hold = holds[deviceID], hold.sessionID == sessionID, hold.holder.person?.memberID != nil else { return }
        holds[deviceID]?.installation = installation
        holds[deviceID]?.installationEvent &+= 1
        settle()
    }

    /// Capture the exact hold in the same actor turn as admission, including agent spectators.
    func admit(
        _ connection: UUID, _ deviceID: String, for access: SessionAccess, previewOnly: Bool = false, input: Bool = false
    ) async -> (refusal: SessionRefusal?, grant: SessionAccessGrant?) {
        guard connections[connection] != nil else { return (.notHeld, nil) }
        // The host can have released a device since the page saw the session report.
        // Check and open in one actor turn, including for replacement streams.
        if previewOnly, access != .view || holds[deviceID] == nil { return (.notHeld, nil) }
        if input {
            guard let hold = holds[deviceID], let entry = activeConnection(connection) else { return (.notHeld, nil) }
            // Preserve the ordinary refusal for another holder. Input
            // cannot resume a waiting hold or keep a hidden device open.
            if hold.holder.key == entry.person.key {
                guard let grant = await accessToShownDevice(connection, deviceID, hold: hold) else { return (.notHeld, nil) }
                return (nil, grant)
            }
        }
        if let refusal = open(connection, deviceID, for: access) { return (refusal, nil) }
        guard let hold = holds[deviceID] else { return (.notHeld, nil) }
        if hold.holder.isAgent {
            if let grant = hold.observers[connection] { return (nil, grant) }
            let grant = accessGrant(for: connections[connection]?.person, on: deviceID)
            holds[deviceID]?.observers[connection] = grant
            return (nil, grant)
        }
        guard let grant = await confirmedAccess(connection, deviceID, hold: hold) else { return (.notHeld, nil) }
        return (nil, grant)
    }

    func openSound(_ connection: UUID, _ deviceID: String) async -> SessionAccessGrant? {
        // Listen follows an already open device. An automatic retarget
        // after End must not open the device or resume a waiting hold.
        guard deviceScope(deviceID) == .full, let hold = holds[deviceID] else { return nil }
        return await accessToShownDevice(connection, deviceID, hold: hold)
    }

    private func accessToShownDevice(_ connection: UUID, _ deviceID: String, hold: Hold) async -> SessionAccessGrant? {
        guard !fleetAgentsOnly, acceptsDevice(deviceID), hold.waitingUntil == nil,
              let entry = activeConnection(connection), entry.shows(deviceID), hold.holder.key == entry.person.key,
              entry.accepts(deviceID, hold: hold, now: clock.now) else { return nil }
        return await confirmedAccess(connection, deviceID, hold: hold)
    }

    func currentAccess(_ connection: UUID, _ deviceID: String) -> SessionAccessGrant? {
        guard let entry = activeConnection(connection), entry.shows(deviceID),
              entry.accepts(deviceID, hold: holds[deviceID], now: clock.now),
              let hold = holds[deviceID], !needsConfirmation(hold), case .person(let owner) = hold.holder, owner.key == entry.person.key,
              drains[deviceID] == nil, failedCleanups[deviceID] == nil, lateWork[deviceID] == nil, !heldBack.contains(deviceID)
        else { return nil }
        return hold.accessGrant
    }

    /// The sessions now and after every change, including completion of a shutdown.
    public func updates() -> AsyncStream<[DeviceSessionState]> {
        let (stream, continuation) = AsyncStream<[DeviceSessionState]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let id = UUID()
        observers[id] = continuation
        continuation.yield(states())
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeObserver(id) }
        }
        return stream
    }

    private func removeObserver(_ id: UUID) {
        observers[id] = nil
    }

    /// On a Mac that serves agents only, whether an agent may claim the real device with this
    /// ID: an enrolled lab phone (`tether serve --lab-devices`). Asked on this actor when a hold
    /// is claimed, never for one already granted, so it must only read memory. Nil, the
    /// default, refuses every real device.
    private var agentMayHoldRealDevice: (@Sendable (String) -> Bool)?

    /// Lets agents claim the real devices `check` accepts; see `agentMayHoldRealDevice`.
    public func setAgentMayHoldRealDevice(_ check: (@Sendable (String) -> Bool)?) {
        agentMayHoldRealDevice = check
    }

    /// Changes the grace period, as a hub does when the Mac joins it. Sessions already waiting
    /// keep their deadline.
    public func setGrace(_ seconds: TimeInterval) {
        grace = max(0, seconds)
        disconnectGrace = nil
    }

    public func setDisconnectGrace(_ seconds: TimeInterval) {
        guard (10...86400).contains(seconds) else { return }
        disconnectGrace = seconds
    }

    private var deleting: Set<String> = []

    func registrationCurrent(_ deviceID: String) -> Bool {
        guard let registryTargets else { return true }
        return registryTargets[deviceID]?.current() == true
    }

    private func acceptsDevice(_ deviceID: String) -> Bool {
        !spent && deviceScope(deviceID) != .unavailable && !deleting.contains(deviceID)
            && registrationCurrent(deviceID)
    }

    func withFreeDevice<Result: Sendable>(
        _ deviceID: String, administrator: UUID, perform: @Sendable () async throws -> Result
    ) async throws -> Result {
        guard !fleetAgentsOnly, connections[administrator]?.person.memberID != nil, mayManageDevices(administrator),
              registrationCurrent(deviceID), deviceScope(deviceID) == .full, let device = devices[deviceID], !device.isReal, !device.isStarting,
              cleanupRefusal(deviceID) == nil, holds[deviceID] == nil, activeStarts[deviceID] == nil,
              !waitingStarts.values.contains(where: { $0.deviceID == deviceID }), deleting.insert(deviceID).inserted else {
            throw SessionRefusal.notHeld
        }
        defer { deleting.remove(deviceID) }
        try Task.checkCancellation()
        return try await perform()
    }

    /// The devices the Mac serves, after every change: whether each runs, and its name for notices.
    public func update(devices list: [SessionDevice]) {
        for device in list where acceptsDevice(device.id) {
            if devices[device.id] == nil, !device.isReal, shutdownStore?.pending(device.id) == true {
                failedShutdowns.insert(device.id)
                reportCleanups()
            }
            if var hold = holds[device.id], hold.offWhenTaken, device.isRunning, devices[device.id]?.isRunning == false {
                // A joined Mac records every admitted boot before it starts. An
                // unmarked boot belongs to someone else, even if we held it first.
                if shutdownStore != nil, hold.bootMarker == nil {
                    hold.offWhenTaken = false
                } else {
                    hold.startedDevice = true
                }
                hold.awaitingRunning = false
                holds[device.id] = hold
            }
            let previous = devices[device.id]
            devices[device.id] = device
            // A cleanup that failed while the device was off or busy may work now it has changed
            // (it booted, say).
            if previous != nil, previous != device,
               failedCleanups[device.id] != nil || drains[device.id] != nil {
                retryFailedCleanups(of: device.id)
            }
        }
    }

    // Registry snapshots are complete. A coalesced update can skip the empty
    // interval between two registrations, so compare tokens even for equal IDs.
    // `news` is what happened to the devices up to this snapshot.
    func updateRegistry(_ targets: [RegistryTarget], news: [DeviceNews] = []) {
        let next = Dictionary(uniqueKeysWithValues: targets.map { ($0.device.id, $0) })
        for item in news { take(item) { next[$0] != nil } }
        var revoked = false
        for (id, previous) in registryTargets ?? [:] where next[id]?.token != previous.token {
            let hold = holds[id]
            if activeStarts[id] != nil || releasedStarts[id] != nil
                || (hold?.offWhenTaken == true && (hold?.startedDevice == true || hold?.bootMarker != nil)) {
                // A replacement must never inherit shutdown work from a lost target.
                expireFleetStart(id)
            }
            // It went out of reach first, and now it is off the list.
            if let missing = holds[id]?.missing { lose(missing) }
            if holds[id]?.deviceStopped == true, next[id] == nil || devices[id]?.isReal == true {
                // Its agent has yet to read that the device stopped. The hold ends after that.
                dropFormerWatchers(of: id)
                if let device = devices[id] {
                    devices[id] = SessionDevice(
                        id: id, name: device.name, isRunning: false, isReal: device.isReal, isEmulator: device.isEmulator)
                }
                continue
            }
            if hold != nil {
                end(id, reason: .revoked)
                revoked = true
            }
            dropFormerWatchers(of: id)
            devices[id] = nil
        }
        registryTargets = next
        update(devices: targets.map(\.device))
        if revoked { settle() }
    }

    public func withdrawDevice(_ deviceID: String) async {
        guard deviceScope(deviceID) == .unavailable else { return }
        let showing = connections.values.filter { $0.shows(deviceID) }
        for id in connections.keys {
            connections[id]?.shown.remove(deviceID)
            connections[id]?.previews.remove(deviceID)
            connections[id]?.touched.remove(deviceID)
        }
        devices[deviceID] = nil
        let sentence = "The Mac stopped sharing this device."
        end(deviceID, reason: nil, telling: sentence)
        dropFormerWatchers(of: deviceID, telling: sentence)
        settle()
        await tellLost(deviceID, to: showing, reason: sentence)
    }

    /// Follows the devices the Mac serves (see `update(devices:)`) until the stream ends.
    public func follow(_ updates: AsyncStream<[SessionDevice]>) {
        following?.cancel()
        following = Task { [weak self] in
            for await devices in updates {
                await self?.update(devices: devices)
            }
        }
    }

    /// The device's name as people see it, for sentences about it.
    public func deviceName(_ deviceID: String) -> String {
        name(of: deviceID)
    }

    // MARK: People

    /// A person's connection was established. Notices kept for them are delivered now.
    public func connect(_ connection: UUID, person: SessionPerson, listener: SessionListener) {
        // A pairing can outlive its membership. After the first roster,
        // accept only current members. Direct Mac pairings have no member ID.
        if let member = person.memberID, let fleetMembers, !membershipCurrent() || !fleetMembers.contains(member) { return }
        connections[connection] = Connection(person: person, listener: listener)
        listener.changed(states())
        for notice in pendingNotices.removeValue(forKey: person.key) ?? [] {
            listener.notice(notice)
        }
    }

    /// The connection ended: the sessions only it showed start to wait.
    public func disconnect(_ connection: UUID) {
        guard connections.removeValue(forKey: connection) != nil else { return }
        revokeObservation(connection)
        settle()
    }

    /// Ends the connection's pictures of agents' devices. `telling` gives, per device, the
    /// sentence the connection is told after this, when it is told one.
    private func revokeObservation(_ connection: UUID, telling sentence: ((String) -> String)? = nil) {
        for id in holds.keys where holds[id]?.observers[connection] != nil {
            holds[id]?.observers.removeValue(forKey: connection)?.revoke(reason: sentence?(id))
        }
        for id in formerWatchers.keys where formerWatchers[id]?[connection] != nil {
            formerWatchers[id]?.removeValue(forKey: connection)?.grant.revoke(reason: sentence?(id))
        }
    }

    func activeConnection(_ id: UUID) -> Connection? {
        guard let entry = connections[id],
              entry.person.memberID == nil || fleetMembers == nil || membershipCurrent() else { return nil }
        return entry
    }

    func resume(_ connection: UUID, _ deviceID: String, sessionID: String) async -> SessionRefusal? {
        guard var entry = activeConnection(connection), entry.person.memberID != nil,
              entry.resumed == nil, entry.shown.isEmpty, entry.touched.isEmpty,
              acceptsDevice(deviceID), let expected = UUID(uuidString: sessionID) else { return .notHeld }
        entry.resumed = (deviceID, expected)
        connections[connection] = entry
        guard entry.accepts(deviceID, hold: holds[deviceID], now: clock.now) else { return .notHeld }
        entry.shown.insert(deviceID)
        connections[connection] = entry
        settle()
        guard let hold = holds[deviceID], await confirmedAccess(connection, deviceID, hold: hold) != nil else { return .notHeld }
        return nil
    }

    /// The devices a client shows now, replacing what it said before (protocol version 10). A
    /// free device it newly shows becomes the person's; one they hold that no connection of
    /// theirs shows any more starts to wait.
    public func show(_ connection: UUID, devices shown: Set<String>, previewing: Set<String> = []) {
        guard var entry = activeConnection(connection) else { return }
        guard !fleetAgentsOnly else { return }
        let shown = shown.filter { acceptsDevice($0) && entry.accepts($0, hold: holds[$0], now: clock.now) }
        let previews = shown.intersection(previewing)
        let added = shown.subtracting(previews).subtracting(entry.shown.subtracting(entry.previews))
        entry.previews = previews
        entry.shown = shown
        entry.touched = []
        connections[connection] = entry
        // A device the Mac is too busy to hand out stays free: the client's stream or message on
        // it is refused with the reason.
        for deviceID in added.sorted() where holds[deviceID] == nil
            && admissionRefusal(for: .person(entry.person), on: deviceID) == nil {
            holds[deviceID] = newHold(for: .person(entry.person), on: deviceID)
        }
        settle()
    }

    /// Asks whether the connection may use a device: `view` for a stream or a screenshot,
    /// `control` for anything else. A free device becomes the person's.
    public func open(_ connection: UUID, _ deviceID: String, for access: SessionAccess) -> SessionRefusal? {
        guard !fleetAgentsOnly, acceptsDevice(deviceID) else { return .notHeld }
        guard var entry = activeConnection(connection) else { return .notHeld }
        guard entry.accepts(deviceID, hold: holds[deviceID], now: clock.now) else { return .notHeld }
        if let refusal = cleanupRefusal(deviceID) { return refusal }
        switch holds[deviceID] {
        case nil:
            if let refusal = admissionRefusal(for: .person(entry.person), on: deviceID) { return refusal }
            holds[deviceID] = newHold(for: .person(entry.person), on: deviceID)
        case let hold? where hold.holder.key == entry.person.key:
            break
        case let hold? where hold.holder.isAgent:
            guard access == .view else { return .agentDriving(hold.state(for: deviceID)) }
        case let hold?:
            return .held(hold.state(for: deviceID))
        }
        entry.touched.insert(deviceID)
        connections[connection] = entry
        settle()
        return nil
    }

    /// The connection stopped streaming a device (an older client's way of leaving it).
    public func release(_ connection: UUID, _ deviceID: String) {
        guard connections[connection]?.touched.remove(deviceID) != nil else { return }
        settle()
    }

    /// The person ends their session: the device is free at once, once what the session left
    /// running is cleaned up (`finishCleanup` waits for that).
    public func endSession(_ connection: UUID, _ deviceID: String) async -> SessionRefusal? {
        guard let entry = activeConnection(connection), let hold = holds[deviceID], hold.holder.key == entry.person.key,
              entry.accepts(deviceID, hold: hold, now: clock.now) else {
            return .notHeld
        }
        let showing = connections.values.filter { $0.person.key == entry.person.key && $0.shows(deviceID) }
        for (id, var other) in connections where other.person.key == entry.person.key {
            other.touched.remove(deviceID)
            connections[id] = other
        }
        let sentence = "You ended your session on \(name(of: deviceID))."
        end(deviceID, reason: nil, telling: sentence)
        await tellLost(deviceID, to: showing, reason: sentence)
        settle()
        return nil
    }

    /// Takes a device over: from a person whose session waits, or from an agent. A person who is
    /// connected and shows the device keeps it. Returns once the previous session is cleaned up
    /// and the device is the caller's to use, or why not.
    public func takeOver(_ connection: UUID, _ deviceID: String) async -> SessionRefusal? {
        if let refusal = await takeOver(connection, deviceID, matching: nil) { return refusal }
        return await handedOver(connection, deviceID)
    }

    /// Hands the device to the connection's person. A remote confirmation must still target the
    /// same agent or period of absence; only an immediate, in-process request can omit the offer.
    /// Taking a device the person already holds succeeds: it is how a page asks again after it was
    /// told the device was still being cleaned up. The device is theirs to use only once
    /// `handedOver` says so.
    func takeOver(_ connection: UUID, _ deviceID: String, matching offer: String?) async -> SessionRefusal? {
        guard !fleetAgentsOnly, acceptsDevice(deviceID), !Task.isCancelled else { return .notHeld }
        guard var entry = activeConnection(connection) else { return .notHeld }
        guard entry.accepts(deviceID, hold: holds[deviceID], now: clock.now) else { return .notHeld }
        let me = SessionHolder.person(entry.person)
        let now = clock.now
        let alreadyMine = holds[deviceID]?.holder.key == me.key
        if !alreadyMine, let refusal = cleanupRefusal(deviceID) { return refusal }
        if let offer, !alreadyMine {
            guard let hold = holds[deviceID], !hold.isExpired(at: now), hold.offer?.uuidString == offer else { return .notHeld }
        }
        var displaced: [Connection] = []
        switch holds[deviceID] {
        case nil:
            if let refusal = admissionRefusal(for: me, on: deviceID) { return refusal }
            holds[deviceID] = newHold(for: me, on: deviceID)
        case let hold? where hold.holder.key == me.key:
            break
        case var hold?:
            if case .person(let previous) = hold.holder {
                guard hold.waitingUntil != nil, !hold.awaitingHandoff else { return .holderPresent(hold.state(for: deviceID)) }
                tell(previous, SessionNotice(deviceID: deviceID, deviceName: name(of: deviceID), reason: .takenOver(by: me), at: now))
            }
            let sentence = tookControl(entry.person, of: deviceID)
            hold.accessGrant.revoke(reason: sentence)
            hold.accessGrant = accessGrant(for: entry.person, on: deviceID)
            for (watcher, grant) in hold.observers {
                // The person taking over may have watched the agent: they are not told they did.
                grant.revoke(reason: connections[watcher]?.person.key == me.key ? nil : sentence)
            }
            hold.observers.removeAll()
            drain(deviceID, after: hold)
            hold.work = SessionWork()
            hold.holder = me
            hold.sessionID = UUID()
            hold.confirmed = false
            hold.confirmationDeadline = nil
            hold.installation = nil
            hold.installationEvent = 0
            hold.since = now
            hold.waitingUntil = nil
            hold.agentDeadline = nil
            holds[deviceID] = hold
            displaced = connections.values.filter { $0.person.key != me.key && $0.shows(deviceID) }
        }
        // A listener can disconnect the requester or end this hold. Commit
        // the connection change before yielding and never write it back later.
        entry.touched.insert(deviceID)
        connections[connection] = entry
        settle()
        guard holds[deviceID] != nil else { return .notHeld }
        if !displaced.isEmpty {
            await tellLost(deviceID, to: displaced, reason: tookControl(entry.person, of: deviceID))
        }
        return nil
    }

    /// Whether the device the connection's person just took over is theirs to use: the previous
    /// session's calls and recordings stop first, waited for at most `handoverWait`.
    func handedOver(_ connection: UUID, _ deviceID: String) async -> SessionRefusal? {
        await finishCleanup(deviceID)
        if let refusal = cleanupRefusal(deviceID) { return refusal }
        guard let hold = holds[deviceID], await confirmedAccess(connection, deviceID, hold: hold) != nil else { return .notHeld }
        return nil
    }

    public func transferSession(
        _ deviceID: String, sessionID: String, to administrator: SessionPerson, replacement: UUID,
        current: @Sendable () -> Bool = { true }
    ) async -> String? {
        guard !Task.isCancelled, let member = administrator.memberID, isCurrentAdministrator(member), acceptsDevice(deviceID),
              var hold = holds[deviceID], hold.sessionID.uuidString == sessionID, replacement != hold.sessionID,
              hold.waitingUntil == nil, !hold.isExpired(at: clock.now),
              let previous = hold.holder.person, let owner = previous.memberID,
              owner != member, fleetMembers?.contains(owner) == true, current(), !Task.isCancelled else {
            return "The session changed. Refresh and choose it again."
        }
        let showing = connections.values.filter { $0.person.key == previous.key && $0.shows(deviceID) }
        for id in connections.keys {
            connections[id]?.shown.remove(deviceID)
            connections[id]?.previews.remove(deviceID)
            connections[id]?.touched.remove(deviceID)
        }
        let sentence = tookControl(administrator, of: deviceID)
        hold.accessGrant.revoke(reason: sentence)
        hold.accessGrant = accessGrant(for: administrator, on: deviceID)
        drain(deviceID, after: hold)
        hold.work = SessionWork()
        hold.holder = .person(administrator)
        hold.sessionID = replacement
        hold.confirmed = false
        hold.confirmationDeadline = nil
        hold.installation = nil
        hold.installationEvent = 0
        hold.since = clock.now
        hold.awaitingHandoff = true
        hold.waitingUntil = hold.since.addingTimeInterval(disconnectGrace ?? grace)
        holds[deviceID] = hold
        tell(previous, SessionNotice(deviceID: deviceID, deviceName: name(of: deviceID), reason: .takenOver(by: hold.holder), at: hold.since))
        settle()
        await tellLost(deviceID, to: showing, reason: sentence)
        await finishCleanup(deviceID)
        return nil
    }

    /// Arm once before the single-use host connects. A refused claim cannot
    /// extend the wait, and a successful one switches to normal lease expiry.
    public func expireUnusedWorker(after interval: TimeInterval) {
        guard afterSingleUse != nil, !spent, holds.isEmpty, unusedDeadline == nil,
              interval.isFinite, interval > 0 else { return }
        unusedDeadline = clock.now.addingTimeInterval(interval)
        schedule()
    }

    private func checkUnusedWorker(at now: Date) {
        guard let unusedDeadline, now >= unusedDeadline else { return }
        retireUnusedWorker()
    }

    /// A private worker can give back an unused guest during a pool drain,
    /// or a warm device under critical memory pressure. Race the first claim on this actor and seal before notifying
    /// the daemon. Only the provider may retire the device and release its slot.
    public func retireIdleWorker(
        _ deviceID: String, draining: Bool = false, underPressure: @Sendable () -> Bool
    ) -> Bool {
        guard fleetAgentsOnly, fleetSingleUse, draining || unusedDeadline != nil, !workerClaimed, !spent,
              holds.isEmpty, connections.isEmpty, activeStarts.isEmpty, waitingStarts.isEmpty,
              devices.count == 1, let device = devices[deviceID],
              !device.isReal, draining || device.isRunning, !device.isStarting,
              cleanupRefusal(deviceID) == nil, !Task.isCancelled,
              underPressure(), !Task.isCancelled, acceptsDevice(deviceID) else { return false }
        retireUnusedWorker()
        schedule()
        return true
    }

    private func retireUnusedWorker() {
        unusedDeadline = nil
        spent = true
        afterSingleUse?()
    }

    // MARK: Agents

    /// An agent's tool call on a device: starts or extends the agent's session, or is refused when
    /// a person holds the device.
    public func agentCall(_ deviceID: String, agent: SessionHolder = .anAgent) -> SessionRefusal? {
        agentCall(deviceID, agent: agent, current: { true })
    }

    /// With a grant this is a continuation of an earlier call. It can only renew that grant.
    func agentCall(
        _ deviceID: String, agent: SessionHolder, under grant: SessionAccessGrant? = nil, current: @Sendable () -> Bool
    ) -> SessionRefusal? {
        // A late timer must not let a claim through after the deadline.
        if unusedDeadline != nil { checkUnusedWorker(at: clock.now) }
        if expireDueAgent(deviceID) == agent { return .notHeld }
        // An abandoned callback can reach this actor after waiting behind cleanup.
        guard !Task.isCancelled else { return .notHeld }
        if current(), let refusal = stoppedRefusal(deviceID, agent: agent) { return refusal }
        if afterSingleUse != nil, !holds.isEmpty, holds[deviceID] == nil { return .notHeld }
        if fleetAgentsOnly {
            guard case .agent(let owner?) = agent, !owner.isEmpty, let device = devices[deviceID] else {
                return .notHeld
            }
            // A real device only as an enrolled lab phone, asked when the hold is claimed. A
            // granted hold goes on under its own rules; the lab ends it when the phone leaves.
            if device.isReal, holds[deviceID] == nil, agentMayHoldRealDevice?(deviceID) != true {
                return .notHeld
            }
        }
        guard acceptsDevice(deviceID) else { return .notHeld }
        if let refusal = cleanupRefusal(deviceID) { return refusal }
        switch holds[deviceID] {
        case nil:
            guard grant == nil else { return .notHeld }
            if let refusal = admissionRefusal(for: agent, on: deviceID) { return refusal }
            guard !Task.isCancelled else { return .notHeld }
            // A warm worker can sit idle for hours after the boot check.
            // Check permission and expiry after probing capacity, before consuming it.
            let ready = !fleetSingleUse || admission.workerReady()
            let permitted = current()
            let now = clock.now
            checkUnusedWorker(at: now)
            guard !spent, permitted, !Task.isCancelled else { return .notHeld }
            guard ready else { return .workerUnavailable }
            if fleetSingleUse { workerClaimed = true }
            unusedDeadline = nil
            holds[deviceID] = newHold(for: agent, on: deviceID, at: now)
        case var hold? where hold.holder.key == agent.key:
            // Scope lookup can block while the link closes or the lease expires.
            guard current(), !Task.isCancelled else { return .notHeld }
            if let grant {
                guard hold.accessGrant === grant, grant.isValid else { return .notHeld }
            }
            let now = clock.now
            guard expireDueAgent(deviceID, at: now) == nil else { return .notHeld }
            hold.agentDeadline = now.addingTimeInterval(grace)
            hold.lastCall = now
            holds[deviceID] = hold
            // Only the agent's private timestamps changed. Keep the earliest
            // expiry armed without waking unrelated member confirmations.
            if hold.holder.isAgent {
                schedule()
                return nil
            }
        case let hold?:
            return .held(hold.state(for: deviceID))
        }
        settle()
        return nil
    }

    /// A member asked, through the fleet hub, to end their session on a device: it is freed at
    /// once, and shut down if the session started it. Returns the sentence the member is refused
    /// with when the session is not theirs (or there is none).
    public func endSession(
        ofMember memberID: String, _ deviceID: String, sessionID: String? = nil, administrator: Bool = false,
        current: @Sendable () -> Bool = { true }
    ) async -> String? {
        guard let hold = holds[deviceID], let person = hold.holder.person, let owner = person.memberID,
              owner == memberID || (administrator && sessionID != nil && isCurrentAdministrator(memberID)) else {
            return "You have no session on \(name(of: deviceID)) to end."
        }
        guard sessionID == nil || hold.sessionID.uuidString == sessionID,
              current(), !Task.isCancelled, !hold.isExpired(at: clock.now) else {
            return "The session changed. Refresh and choose it again."
        }
        let showing = connections.values.filter { $0.person.key == person.key && $0.shows(deviceID) }
        stopShowing(deviceID, to: person)
        let reason = owner == memberID
            ? "You ended your session on \(name(of: deviceID)) from the fleet page."
            : "A fleet administrator ended your session on \(name(of: deviceID))."
        end(deviceID, reason: nil, telling: reason)
        await tellLost(deviceID, to: showing, reason: reason)
        settle()
        await finishCleanup(deviceID)
        return nil
    }

    /// Forgets that the person's connections show the device, so that none of them takes it again
    /// by itself.
    func stopShowing(_ deviceID: String, to person: SessionPerson) {
        for (id, var other) in connections where other.person.key == person.key {
            other.touched.remove(deviceID)
            other.shown.remove(deviceID)
            other.previews.remove(deviceID)
            connections[id] = other
        }
    }

    /// The agent is done with a device. Returns whether it held a session there.
    @discardableResult
    public func agentDone(_ deviceID: String, agent: SessionHolder = .anAgent) -> Bool {
        guard holds[deviceID]?.holder.key == agent.key else { return false }
        end(deviceID, reason: nil, watchersStay: true)
        settle()
        return true
    }

    // MARK: Ending sessions

    /// Ends every session of the person, as a removed pairing does, and frees their devices.
    public func endSessions(ofPerson key: String, reason: SessionNotice.Reason = .revoked) async {
        await endSessions(where: { $0.person?.key == key }, reason: reason)
    }

    nonisolated static let deleteFree = "delete_free_simulator"
    nonisolated static let managementTools: Set<String> = ["create_simulator", "duplicate_emulator", "delete_simulator", deleteFree]

    func mayManageDevices(_ connection: UUID) -> Bool {
        guard let person = activeConnection(connection)?.person else { return false }
        guard let member = person.memberID else { return true }
        return isCurrentAdministrator(member)
    }

    private func isCurrentAdministrator(_ member: String) -> Bool {
        administrators.contains(member) && membershipCurrent()
    }

    /// Whether `member` is in the roster the hub sent last, over a link that is still current.
    /// False before any roster arrived. A hub link opens a pairing only for such a member, so a
    /// member's pairing never exists without a roster that lists them.
    public func isCurrentMember(_ member: String) -> Bool {
        fleetMembers?.contains(member) == true && membershipCurrent()
    }

    /// Ends the sessions of hub members who are no longer in the fleet: their invite was removed.
    public func endSessions(
        ofMembersNotIn members: Set<String>, administrators: Set<String> = [], requiresConfirmation: Bool = false,
        current: @escaping @Sendable () -> Bool = { true }
    ) async {
        // A replacement link can carry the same roster. Detach the old
        // sockets before accepting it, retaining the ordinary resume window.
        let replaced = fleetMembers != nil && !membershipCurrent()
        if replaced || self.requiresConfirmation != requiresConfirmation {
            for id in holds.keys { holds[id]?.confirmed = false }
        }
        self.requiresConfirmation = requiresConfirmation
        if replaced {
            for (id, entry) in connections where entry.person.memberID != nil {
                connections[id] = nil
                revokeObservation(id)
            }
        }
        fleetMembers = members
        self.administrators = administrators.intersection(members)
        membershipCurrent = current
        await endSessions(where: { holder in
            guard let member = holder.person?.memberID else { return false }
            return !members.contains(member)
        }, reason: .revoked)
    }

    /// Ends every session, as Tether stopping does, and waits for the cleanup after them and for
    /// the devices those sessions started to shut down. Calls still under way are waited for at
    /// most `handoverWait` (`hurryDrains`).
    public func endAll(reason: SessionNotice.Reason = .stopped) async {
        unusedDeadline = nil
        if afterSingleUse != nil { spent = true }
        await endSessions(where: { _ in true }, reason: reason)
        hurryDrains()
        for deviceID in Array(formerWatchers.keys) { dropFormerWatchers(of: deviceID) }
        following?.cancel()
        reportUntoldStops()
        timer?.cancel()
        timer = nil
        timerDeadline = nil
        await finishShutdowns()
    }

    /// Waits for the cleanups and shutdowns under way.
    public func finishShutdowns() async {
        // Each task removes itself before returning. A waiter must never clear a later shutdown.
        while let task = drains.values.first?.task ?? shutdowns.values.first { await task.value }
    }

    /// After sleep the actor can receive a request before its timer fires.
    /// Expire in the same turn so a late heartbeat cannot extend its own lease.
    @discardableResult
    func expireDueAgent(_ deviceID: String, at now: Date? = nil) -> SessionHolder? {
        guard let hold = holds[deviceID], let deadline = hold.agentDeadline,
              deadline <= (now ?? clock.now) else { return nil }
        end(deviceID, reason: .expired, watchersStay: true)
        settle()
        return hold.holder
    }

    /// Ends what is due: sessions whose grace period ran out, agents that stopped calling.
    public func tick() {
        let now = clock.now
        checkUnusedWorker(at: now)
        for (deviceID, hold) in holds where hold.isExpired(at: now) {
            end(deviceID, reason: .expired, watchersStay: true)
        }
        settle()
    }

    private func endSessions(where matches: (SessionHolder) -> Bool, reason: SessionNotice.Reason) async {
        // Revoke the entire snapshot in one actor turn. A callback can
        // otherwise acquire a new hold on the next device in the batch.
        var notifications: [(String, [Connection])] = []
        let sentence = { (deviceID: String) in "Your session on \(self.name(of: deviceID)) ended." }
        for (deviceID, hold) in holds where matches(hold.holder) {
            if reason != .revoked {
                let shows = connections.values.filter { $0.person.key == hold.holder.key && $0.shows(deviceID) }
                notifications.append((deviceID, shows))
            }
            // An agent's watchers are not told this sentence: it is not their session.
            end(deviceID, reason: reason, telling: hold.holder.isAgent ? nil : sentence(deviceID))
        }
        if reason == .revoked {
            // Remove idle and observing connections too. A spectator shares
            // the agent's picture but must never revoke the agent's grant.
            for (id, entry) in connections where matches(.person(entry.person)) {
                connections[id] = nil
                revokeObservation(id, telling: sentence)
                for device in entry.shown.union(entry.touched) {
                    notifications.append((device, [entry]))
                }
            }
        }
        settle()
        for (deviceID, shows) in notifications {
            await tellLost(deviceID, to: shows, reason: sentence(deviceID))
        }
    }

    // MARK: Inside

    func accessGrant(for person: SessionPerson?, on deviceID: String) -> SessionAccessGrant {
        let member = person?.memberID != nil && fleetMembers != nil ? membershipCurrent : nil
        let current = registryTargets?[deviceID]?.current
        let tracked = registryTargets != nil
        return SessionAccessGrant {
            (current?() ?? !tracked) && (member?() ?? true)
        }
    }

    private func newHold(for holder: SessionHolder, on deviceID: String, at grant: Date? = nil) -> Hold {
        let now = grant ?? clock.now
        var hold = Hold(
            holder: holder, accessGrant: accessGrant(for: holder.person, on: deviceID), since: now,
            agentDeadline: holder.isAgent ? now.addingTimeInterval(grace) : nil,
            offWhenTaken: devices[deviceID]?.isRunning == false, lastCall: holder.isAgent ? now : nil
        )
        // Whoever watched the last agent's session watches on while the device is an agent's, or
        // their own: then until this session's access ends. Anyone else's session ends it.
        for (connection, watcher) in formerWatchers.removeValue(forKey: deviceID) ?? [:] {
            if holder.isAgent {
                hold.observers[connection] = watcher.grant
            } else if holder.key == watcher.person {
                let grant = watcher.grant
                // The picture ends with the session, and with the sentence it ends with.
                let session = hold.accessGrant
                session.whenRevoked(UUID()) { [weak session] in grant.revoke(reason: session?.revocationReason) }
            } else {
                watcher.grant.revoke()
            }
        }
        return hold
    }

    /// Ends the pictures of an agent's former session on the device: the device is gone or
    /// changed, or remote access stops.
    private func dropFormerWatchers(of deviceID: String, telling sentence: String? = nil) {
        for watcher in (formerWatchers.removeValue(forKey: deviceID) ?? [:]).values { watcher.grant.revoke(reason: sentence) }
    }

    /// Persist before granting a Fleet start. A cold hold retains its marker across
    /// restarts and handoffs, including when inventory lags the boot callback.
    /// Returns why the start is refused, or nil. The Mac's place for the device is
    /// taken here, in the same turn, so that two starts cannot both get the last one.
    func recordStart(_ deviceID: String, owner: String?, browser: UUID? = nil) -> StartRefusal? {
        let place = UUID()
        if let limit = admission.places.take(deviceID, place) { return .limit(limit) }
        guard recordMarker(deviceID, owner: owner, browser: browser) else {
            admission.places.giveBack(deviceID, place)
            return .storage
        }
        forgetStart(deviceID)
        activeStarts[deviceID] = ActiveStart(
            requiresCleanup: shutdownStore != nil || owner != nil,
            deadline: clock.now.addingTimeInterval(owner == nil ? admission.localStartLimit : admission.fleetStartLimit),
            owner: owner, browser: browser, sessionID: holds[deviceID]?.sessionID, place: place
        )
        return nil
    }

    /// The start no longer counts: its place is free unless the device runs.
    func forgetStart(_ deviceID: String) {
        guard let start = activeStarts.removeValue(forKey: deviceID) else { return }
        admission.places.giveBack(deviceID, start.place)
    }

    private func recordMarker(_ deviceID: String, owner: String?, browser: UUID?) -> Bool {
        // A joined Mac can also start devices through local MCP or the CLI.
        // A missing agent name does not exempt that boot from crash recovery.
        if let shutdownStore {
            guard var hold = holds[deviceID], browser != nil ? hold.holder.person != nil : hold.holder == .agent(name: owner),
                  devices[deviceID]?.isReal == false else { return false }
            do {
                if let marker = hold.bootMarker {
                    try marker.verify()
                } else {
                    hold.bootMarker = try shutdownStore.begin(deviceID)
                    holds[deviceID] = hold
                }
            } catch {
                failedShutdowns.insert(deviceID)
                publishCleanup()
                return false
            }
        }
        return true
    }

    /// Frees a device. `reason` is nil when the holder ended the session themselves.
    /// `watchersStay` when an agent let the device go or stopped calling: whoever watched it
    /// watches on until someone else takes the device. Otherwise their picture ends now.
    /// `telling` is the sentence the caller tells the connections that showed the device, once
    /// this returns: the streams that end with the session's access end with it too
    /// (`SessionAccessGrant.revoke(reason:)`), so the two never disagree.
    func end(_ deviceID: String, reason: SessionNotice.Reason?, watchersStay: Bool = false, telling sentence: String? = nil) {
        guard let hold = holds.removeValue(forKey: deviceID) else { return }
        // Kept for this hold only: see `updateRegistry`.
        defer { if hold.deviceStopped, let registryTargets, registryTargets[deviceID] == nil { devices[deviceID] = nil } }
        // Seal admission before signalling teardown. A stale inventory or a second
        // call from the same owner cannot acquire another lease on this host.
        if let afterSingleUse {
            spent = true
            afterSingleUse()
        }
        hold.accessGrant.revoke(reason: sentence)
        for (connection, grant) in hold.observers {
            if watchersStay, let person = connections[connection]?.person.key {
                formerWatchers[deviceID, default: [:]][connection] = (person, grant)
            } else {
                grant.revoke(reason: sentence)
            }
        }
        drain(deviceID, after: hold)
        if let reason, case .person(let person) = hold.holder {
            tell(person, SessionNotice(deviceID: deviceID, deviceName: name(of: deviceID), reason: reason, at: clock.now))
        }
        guard let device = devices[deviceID], !device.isReal else { return }
        // A Fleet start can outlive its owner. Keep the barrier until the
        // matching callback arrives, even if boot has yet to appear in inventory.
        guard !failedShutdowns.contains(deviceID) else { return }
        let active = activeStarts[deviceID]
        guard active?.requiresCleanup == true || (hold.offWhenTaken && hold.bootMarker != nil)
                || (hold.startedDevice && device.isRunning) else { return }
        let marker: SessionShutdownStore.Marker?
        do {
            marker = try hold.bootMarker ?? shutdownStore?.begin(deviceID)
        } catch {
            failedShutdowns.insert(deviceID)
            publishCleanup()
            return
        }
        if let start = active, start.requiresCleanup {
            let deadline = start.deadline
            releasedStarts[deviceID] = (hold.offWhenTaken, marker)
            shutdowns[deviceID] = Task {
                try? await clock.sleep(until: deadline)
                guard !Task.isCancelled else { return }
                expireFleetStart(deviceID)
            }
        } else {
            stopReleasedDevice(device, marker: marker)
        }
    }

    func finishReleasedStart(_ deviceID: String) {
        guard let (cold, marker) = releasedStarts.removeValue(forKey: deviceID) else {
            // A restart on an already-running developer device needs no later stop.
            if let hold = holds[deviceID], !hold.offWhenTaken, let marker = hold.bootMarker {
                holds[deviceID]?.bootMarker = nil
                do { try marker.finish() } catch {
                    failedShutdowns.insert(deviceID)
                    publishCleanup()
                }
            }
            return
        }
        shutdowns.removeValue(forKey: deviceID)?.cancel()
        if cold {
            guard let device = devices[deviceID], !device.isReal else {
                failedShutdowns.insert(deviceID)
                publishCleanup()
                return
            }
            stopReleasedDevice(device, marker: marker)
        } else {
            do { try marker?.finish() } catch { failedShutdowns.insert(deviceID) }
            publishCleanup()
        }
    }

    func expireFleetStart(_ deviceID: String) {
        forgetStart(deviceID)
        if releasedStarts.removeValue(forKey: deviceID) != nil {
            shutdowns.removeValue(forKey: deviceID)?.cancel()
        } else if holds[deviceID]?.bootMarker == nil, devices[deviceID]?.isReal == false {
            // A lost callback can also time out before the owner releases.
            _ = try? shutdownStore?.begin(deviceID)
        }
        failedShutdowns.insert(deviceID)
        publishCleanup()
    }

    func publishCleanup() {
        reportCleanups()
        watchStalls()
        let snapshot = states()
        for observer in observers.values { observer.yield(snapshot) }
    }

    private func stopReleasedDevice(_ device: SessionDevice, marker: SessionShutdownStore.Marker?) {
        let deviceID = device.id
        let shutDown = self.shutDown
        let target = registryTargets?[deviceID]
        // Install the barrier in the same actor turn that removed the hold. Inventory
        // updates can arrive out of order, so a reported power change cannot lift it.
        shutdowns[deviceID] = Task {
            // What the session left running stops before the device does.
            while let drain = drains[deviceID]?.task { await drain.value }
            stopBegins(deviceID)
            do {
                if let target {
                    try await target.stop()
                } else {
                    try await shutDown(deviceID)
                }
                try marker?.finish()
                // The registry stream can lag the backend. The next grant must know
                // it is starting a stopped device even before the next inventory event.
                if devices[deviceID] == device {
                    devices[deviceID] = SessionDevice(
                        id: deviceID, name: device.name, isRunning: false, isReal: false, isEmulator: device.isEmulator
                    )
                }
                stopEnded(deviceID, stopped: true)
            } catch {
                failedShutdowns.insert(deviceID)
                stopEnded(deviceID, stopped: false)
            }
            shutdowns[deviceID] = nil
            publishCleanup()
        }
        watchStalls()
    }

    /// Whether a shutdown is under way, and not only waiting for a start to end.
    func isShuttingDown(_ deviceID: String) -> Bool {
        shutdowns[deviceID] != nil && releasedStarts[deviceID] == nil
    }

    var shutdownsUnderWay: [String] { shutdowns.keys.filter(isShuttingDown) }

    /// Delivers a notice to the person's connections, or keeps it until they connect.
    private func tell(_ person: SessionPerson, _ notice: SessionNotice) {
        let theirs = connections.values.filter { $0.person.key == person.key }
        if theirs.isEmpty {
            pendingNotices[person.key, default: []].append(notice)
        } else {
            for connection in theirs { connection.listener.notice(notice) }
        }
    }

    func tookControl(_ person: SessionPerson, of deviceID: String) -> String {
        "\(person.name) took control of \(name(of: deviceID))."
    }

    func tellLost(_ deviceID: String, to targets: [Connection], reason: String) async {
        for connection in targets { await connection.listener.lost(deviceID, reason) }
    }

    func name(of deviceID: String) -> String {
        devices[deviceID]?.name ?? "The device"
    }

    /// Sets which sessions wait, schedules the next deadline and tells everyone what changed.
    func settle() {
        let now = clock.now
        for (deviceID, var hold) in holds {
            // A roster update can disable confirmation before the timer fires.
            // Preserve any deadline already reached until tick retires the hold.
            guard case .person(let person) = hold.holder, !hold.isExpired(at: now) else { continue }
            let shown = connections.values.contains {
                $0.person.key == person.key && $0.shows(deviceID) && $0.accepts(deviceID, hold: hold, now: now)
            }
            // A tab can leave and return before the hub replies. Its pending
            // hold keeps the original deadline through the disconnect grace.
            let pending = hold.confirmationDeadline
            if !needsConfirmation(hold) {
                hold.confirmationDeadline = nil
            } else if shown, pending == nil {
                hold.confirmationDeadline = now.addingTimeInterval(10)
            }
            if shown, hold.waitingUntil != nil {
                // A waiting hold may have outlived its original hub link.
                if !hold.accessGrant.isValid { hold.accessGrant = accessGrant(for: person, on: deviceID) }
                hold.awaitingHandoff = false
                hold.waitingUntil = nil
            } else if !shown, hold.waitingUntil == nil {
                hold.accessGrant.revoke()
                hold.accessGrant = accessGrant(for: person, on: deviceID)
                let interval = person.memberID == nil ? grace : disconnectGrace ?? grace
                // Even the same holder leaving twice needs two confirmations.
                hold.takeoverID = UUID()
                hold.waitingUntil = now.addingTimeInterval(interval)
            } else if pending == hold.confirmationDeadline {
                continue
            }
            holds[deviceID] = hold
        }
        for waiter in confirmationWaiters.values { waiter.yield() }
        schedule()
        let states = states()
        guard states != published else { return }
        published = states
        for observer in observers.values { observer.yield(states) }
        for connection in connections.values { connection.listener.changed(states) }
    }

    func schedule() {
        let next = unusedDeadline ?? holds.values.lazy.compactMap { hold -> Date? in
            guard let pending = hold.confirmationDeadline else { return hold.waitingUntil ?? hold.agentDeadline }
            return min(pending, hold.waitingUntil ?? pending)
        }.min()
        guard next != timerDeadline else { return }
        timer?.cancel()
        timerDeadline = next
        guard let next else {
            timer = nil
            return
        }
        let clock = self.clock
        timer = Task { [weak self] in
            do { try await clock.sleep(until: next) } catch { return }
            await self?.timerFired(for: next)
        }
    }

    private func timerFired(for deadline: Date) {
        guard timerDeadline == deadline else { return }
        timerDeadline = nil
        timer = nil
        tick()
    }
}
