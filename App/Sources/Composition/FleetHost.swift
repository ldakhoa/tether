import Foundation
import Synchronization
import TetherAgent
import TetherCore
import TetherHost
import TetherHubLink
import TetherRemoteHost

struct FleetEnrollment: Codable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let origin: String
    private let token: String
    /// The identifiers of the simulators and emulators the fleet gets; nil shares all of them, as
    /// an enrollment does that was saved before they could be chosen.
    var devices: [String]?

    init(address: String, token: String, devices: [String]? = nil) throws {
        let token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        let prefix = "thub_host_"
        let body = token.dropFirst(prefix.count)
        guard token.hasPrefix(prefix), body.utf8.count == 43,
              body.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) else {
            throw RemoteRefusal("Enter this Mac’s host token from tether hub host add, not a member invitation or API token.")
        }
        origin = try HubLink.origin(of: address)
        self.token = token
        self.devices = devices
    }

    var offer: DeviceOffer { DeviceOffer(virtualIDs: devices.map { Set($0.map { DeviceID($0) }) }) }

    var description: String { origin }
    var debugDescription: String { description }

    func validated() throws -> Self { try Self(address: origin, token: token, devices: devices) }

    func display(_ text: String) -> String {
        String(text.replacingOccurrences(of: token, with: "[redacted]")
            .components(separatedBy: .controlCharacters).joined(separator: " ").prefix(320))
    }

    func link(
        server: RemoteControlServer, sharing: HostSessions, agents: HubLink.Agents, memory: HubLink.Memory
    ) throws -> HubLink {
        try sharing.link(server: server, hub: origin, token: token, agents: agents, memory: memory)
    }
}

protocol FleetLink: Sendable {
    func setAllowsAgents(_ allowed: Bool, extras: HubLink.HoldExtras)
    func statusUpdates() -> AsyncStream<HubLinkStatus>
    func events() -> AsyncStream<HubLinkEvent>
    func start()
    func stop() async
    /// Stops when Tether quits; `keepEvents()` follows once the devices are shut down.
    func leave() async
    func keepEvents() async
    /// Says that Tether shut `devices` down because it quits.
    func keepStops(of devices: [String]) async
}

extension HubLink: FleetLink {
    func keepEvents() async { await keepEvents(within: Self.keepWait) }
    func keepStops(of devices: [String]) async { await keepStops(of: devices, within: Self.keepWait) }
}

struct FleetConnection: Sendable {
    let service: any RemoteControlService
    let link: any FleetLink
    let sessions: DeviceSessions
    var usb: FleetUSBDevices?

    func sharedID(_ deviceID: String) -> String? {
        guard let usb else { return deviceID }
        return usb.remoteID(for: deviceID)
    }
}

actor FleetHost: AgentDeviceHolds {
    private var connection: FleetConnection?
    private var closed = false
    private var stopping = false
    /// The connection that was there when Tether began to quit.
    private var left: FleetConnection?
    /// Connections that stopped while they still had something to clean up on a device (a call
    /// that outlived its wait, a cleanup that failed and is being tried again). Each stays
    /// responsible for those devices, and only those are refused until it is done with them.
    private var retired: [Retired] = []
    private var access = Access()

    private struct Retired {
        let sessions: DeviceSessions
        let usb: FleetUSBDevices?
    }

    private final class Access: Sendable {
        let valid = Mutex(true)
    }

    func activate(_ connection: FleetConnection) async throws {
        guard !closed, !stopping, self.connection == nil else { return try await refuse(connection) }
        // The devices an earlier connection still cleans up after are refused by this one too,
        // each until that cleanup is done; every other device is available at once. Turning
        // fleet access on again also tries the failed cleanups again now.
        var remaining: [Retired] = []
        for previous in retired {
            let unfinished = await previous.sessions.devicesWithUnfinishedCleanup
            guard !unfinished.isEmpty else { continue }
            remaining.append(previous)
            for id in unfinished {
                if let local = previous.usb?.localID(forAlias: id) {
                    connection.usb?.holdBack(local, cleanedUpAs: id, by: previous.sessions)
                } else {
                    await connection.sessions.holdBack(id, cleanedUpBy: previous.sessions)
                }
            }
            await previous.sessions.retryFailedCleanups()
        }
        guard !closed, !stopping, self.connection == nil else { return try await refuse(connection) }
        retired = remaining
        access = Access()
        self.connection = connection
    }

    private func refuse(_ connection: FleetConnection) async throws {
        connection.usb?.reset()
        await connection.link.stop()
        await connection.sessions.endAll()
        throw CancellationError()
    }

    func stop(quitting: Bool = false) async {
        if quitting { closed = true }
        guard let connection else { return }
        stopping = true
        if quitting { left = connection }
        access.valid.withLock { $0 = false }
        self.connection = nil
        connection.usb?.reset()
        connection.service.stop()
        if quitting { await connection.link.leave() } else { await connection.link.stop() }
        await connection.sessions.endAll()
        // The stops above have no link any more: the hub hears of them after the next start.
        if quitting { await connection.link.keepEvents() }
        if await connection.sessions.hasUnfinishedCleanup {
            retired.append(Retired(sessions: connection.sessions, usb: connection.usb))
        }
        stopping = false
    }

    /// Tether shut `devices` down for its owner while it quits. The fleet hears of it after the
    /// next start, of the devices it had.
    func stoppedAtQuit(_ devices: [String]) async {
        guard let left else { return }
        await left.link.keepStops(of: devices.filter { left.sharedID($0) != nil })
    }

    func agentCall(deviceID: String) async -> String? {
        guard let connection, let shared = connection.sharedID(deviceID) else { return nil }
        return await connection.sessions.agentRefusal(shared)
    }

    func release(deviceID: String) async -> Bool {
        guard let connection, let shared = connection.sharedID(deviceID) else { return false }
        return await connection.sessions.agentDone(shared)
    }

    func beginStart(deviceID: String) async -> AgentStartAnswer {
        guard let sessions = connection?.sessions, connection?.sharedID(deviceID) == deviceID else { return .go(note: nil) }
        switch await sessions.beginStart(deviceID, by: .agent) {
        case .go(let note):
            guard connection?.sessions === sessions else {
                await sessions.endStart(deviceID)
                return .refused("Fleet access changed while this start was waiting. Try again.")
            }
            return .go(note: note)
        case .refused(let sentence): return .refused(sentence)
        }
    }

    func capacity() async -> MacCapacityReport? {
        await connection?.sessions.capacityReport()
    }

    func use(of deviceID: String) async -> DeviceUse? {
        guard let connection, let shared = connection.sharedID(deviceID) else { return nil }
        return await connection.sessions.use(of: shared)
    }

    func closing(_ deviceID: String, ending useID: String?, stop: @Sendable () async throws -> Void) async throws {
        guard let connection, let shared = connection.sharedID(deviceID) else { return try await stop() }
        try await connection.sessions.whileUnused(shared, ending: useID, perform: stop)
    }

    func endStart(deviceID: String) async {
        await connection?.sessions.endStart(deviceID)
    }

    func claimWork(deviceID: String) async -> AgentWorkAdmission {
        guard !closed, !stopping else { return .refused("Fleet access is stopping.") }
        guard let connection, let shared = connection.sharedID(deviceID) else {
            // A local call on an unshared device has no session to clean up. Do not turn a
            // managed call into one of these if the grant disappears during approval.
            let renew: @Sendable () async -> String? = { [weak self] in
                await self?.isUnshared(deviceID) == true ? nil : "Fleet access changed. Try again."
            }
            return .allowed(AgentWorkPermit(renew: renew) {
                guard await renew() == nil else { return nil }
                return { _ in true }
            })
        }
        let access = self.access
        let usb = connection.usb
        return await connection.sessions.claimAgentWork(shared, current: {
            access.valid.withLock { $0 } && (usb?.permitsWork(on: deviceID, as: shared, register: false) ?? true)
        }, permitsWork: {
            usb?.permitsWork(on: deviceID, as: shared, register: true) ?? true
        })
    }

    private func isUnshared(_ id: String) async -> Bool {
        if await retiredCleansUp(id) { return false }
        return !closed && !stopping && connection?.sharedID(id) == nil && connection?.usb?.isCleaning(id) != true
    }

    /// Whether a connection that stopped still cleans up after the device, under its own ID or
    /// under a USB alias it was shared as.
    private func retiredCleansUp(_ localID: String) async -> Bool {
        for previous in retired {
            let unfinished = await previous.sessions.devicesWithUnfinishedCleanup
            if unfinished.contains(localID) { return true }
            guard let usb = previous.usb else { continue }
            if usb.isCleaning(localID) || usb.aliases(of: localID).contains(where: unfinished.contains) { return true }
        }
        return false
    }
}

struct FleetHosting: Sendable {
    let host: FleetHost
    /// Uses up a link and returns the host token it stands for.
    var exchange: @Sendable (FleetJoinLink) async throws -> String = { try await $0.exchange() }
    let make: @Sendable (FleetEnrollment) async throws -> FleetConnection

    static func live(
        host: FleetHost, backends: [any DeviceBackend], registry: DeviceRegistry, server: TetherAgentServer,
        adbServer: Broadcaster<Bool>
    ) -> Self {
        Self(host: host) { enrollment in
            let state = Tether.identity.bundleSupportDirectory()
            try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let shutdownStore = try SessionShutdownStore(state: state)
            let usb = FleetUSBDevices(registry: registry, offer: enrollment.offer)
            await registry.observeLifecycle(usb)
            let devices = DeviceRegistry(backends: backends + [usb], offer: enrollment.offer, stops: registry.stops)
            await devices.start()
            await devices.refresh()
            let sharing = await HostSessions(registry: devices, shutdownStore: shutdownStore, deviceScope: usb.scope)
            let sessions = sharing.sessions
            usb.bind(to: devices, sessions: sessions)
            let remote = LiveRemoteControl(
                registry: devices, store: MemorySecureStore(),
                toolRunner: AgentToolRunner(server: server, fleetRegistry: registry, makesDevices: enrollment.devices == nil), sessions: sessions
            )
            do {
                let link = try enrollment.link(
                    server: remote.loaded(), sharing: sharing, agents: .init(server: server, state: state, devicePorts: HostPorts()),
                    memory: .init(state: state)
                )
                _ = link.followAdbServer(adbServer.stream())
                return FleetConnection(service: remote, link: link, sessions: sessions, usb: usb)
            } catch {
                await sessions.endAll()
                throw error
            }
        }
    }
}
