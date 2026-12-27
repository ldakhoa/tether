import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost

final class FleetUSBDevices: DeviceBackend, DeviceLifecycleObserver {
    struct Choice: Identifiable, Equatable, Sendable {
        let id = UUID()
        let device: DeviceDescriptor
        var shared = false
    }

    private struct State {
        var choices: [Choice] = []
        var grants: [DeviceID: USBGrant] = [:]
        var virtual: Set<DeviceID> = []
        var withdrawn: (@Sendable (DeviceID, DeviceID) -> Void)?
        var agentWork: Set<DeviceID> = []
        var cleaning: [DeviceID: DeviceID] = [:]
        /// Every alias a device was shared as, to the device: a connection that stopped can
        /// still be cleaning up after one.
        var aliases: [DeviceID: DeviceID] = [:]

        mutating func revoke(_ device: DeviceID) {
            guard let grant = grants.removeValue(forKey: device) else { return }
            grant.revoke()
            if agentWork.remove(grant.alias.id) != nil, withdrawn != nil {
                cleaning[device] = grant.alias.id
            }
            withdrawn?(device, grant.alias.id)
        }
    }

    static let backendID = "fleet-usb"
    let id = FleetUSBDevices.backendID
    let displayName = "Shared USB Devices"
    private let registry: DeviceRegistry
    /// The simulators and emulators the fleet gets. Any other is as private as a real device.
    private let offer: DeviceOffer
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true, initial: [])
    private let options = Broadcaster<[Choice]>(delivery: .latestOnly, replaysLatest: true, initial: [])

    init(registry: DeviceRegistry, offer: DeviceOffer = .everything) {
        self.registry = registry
        self.offer = offer
    }

    func bind(to devices: DeviceRegistry, sessions: DeviceSessions) {
        state.withLock { state in
            state.withdrawn = { [weak devices, weak sessions, weak self] device, alias in
                Task { [weak devices, weak sessions, weak self] in
                    await sessions?.withdrawDevice(alias.rawValue)
                    await devices?.closeSession(for: alias)
                    guard let sessions, self?.isCleaning(device.rawValue) == true,
                          await sessions.finishedCleanup(of: alias.rawValue) else { return }
                    self?.state.withLock { state in
                        if state.cleaning[device] == alias { state.cleaning[device] = nil }
                    }
                }
            }
        }
    }

    var choices: [Choice] { state.withLock { $0.choices } }
    func choiceUpdates() -> AsyncStream<[Choice]> { options.stream() }
    func devices() async -> [DeviceDescriptor] { changes.latest ?? [] }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { state.withLock { _ in changes.stream() } }

    func devicesChanged(_ devices: [DeviceDescriptor], closing: DeviceID?) {
        let grouped = Dictionary(grouping: devices) { $0.id.rawValue.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        let unique = devices.filter { device in
            let raw = device.id.rawValue
            return !raw.isEmpty && raw == raw.trimmingCharacters(in: .whitespacesAndNewlines) && grouped[raw.lowercased()]?.count == 1
        }
        let eligible = unique.filter {
            $0.kind == .physical && $0.isBooted && $0.connection == .usb && $0.unavailabilityReason == nil
                && [.iOS, .iPadOS, .android].contains($0.platform)
        }
        state.withLock { state in
            state.virtual = Set(unique.filter { $0.kind != .physical && offer.includes($0) }.map(\.id))
            let next = eligible.map { device in
                if device.id != closing, let existing = state.choices.first(where: { $0.device == device }) { return existing }
                return Choice(device: device)
            }
            guard next != state.choices else { return }
            let retained = Set(next.filter(\.shared).map(\.device.id))
            for key in state.grants.keys where !retained.contains(key) { state.revoke(key) }
            state.choices = next
            publish(state)
        }
    }

    func share(_ choice: Choice) -> Bool {
        state.withLock { state in
            guard !choice.shared, let index = state.choices.firstIndex(of: choice) else { return false }
            let grant = USBGrant(choice.device, backendID: id)
            state.grants[choice.device.id] = grant
            state.aliases[grant.alias.id] = choice.device.id
            state.choices[index].shared = true
            publish(state)
            return true
        }
    }

    func unshare(_ choice: Choice) {
        state.withLock { state in
            guard choice.shared, let index = state.choices.firstIndex(of: choice) else { return }
            state.revoke(choice.device.id)
            state.choices[index] = Choice(device: choice.device)
            publish(state)
        }
    }

    func reset() {
        state.withLock { state in
            for key in state.grants.keys { state.revoke(key) }
            state.choices = state.choices.map { Choice(device: $0.device) }
            publish(state)
        }
    }

    private func publish(_ state: State) {
        options.send(state.choices)
        changes.send(state.choices.compactMap { state.grants[$0.device.id]?.alias })
    }

    func scope(_ remoteID: String) -> SessionDeviceScope {
        state.withLock { state in
            if state.virtual.contains(DeviceID(remoteID)) { return .full }
            guard let grant = state.grants.values.first(where: { $0.alias.id.rawValue == remoteID }),
                  state.cleaning[grant.local.id] == nil else { return .unavailable }
            return .screenAndInput
        }
    }

    /// A renewed grant has a new alias, but recording and capture use the local device.
    /// Keep the replacement unavailable until the old alias has finished its cleanup.
    /// Checking a call's hold alone leaves nothing to clean up.
    func permitsWork(on localID: String, as shared: String, register: Bool) -> Bool {
        let id = DeviceID(localID)
        return state.withLock { state in
            if state.virtual.contains(id) { return localID == shared }
            guard state.cleaning[id] == nil, let grant = state.grants[id], grant.alias.id.rawValue == shared else { return false }
            if register { state.agentWork.insert(grant.alias.id) }
            return true
        }
    }

    func isCleaning(_ localID: String) -> Bool {
        state.withLock { $0.cleaning[DeviceID(localID)] != nil }
    }

    /// The device `alias` stood for.
    func localID(forAlias alias: String) -> DeviceID? {
        state.withLock { $0.aliases[DeviceID(alias)] }
    }

    func aliases(of localID: String) -> [String] {
        state.withLock { state in state.aliases.filter { $0.value.rawValue == localID }.map(\.key.rawValue) }
    }

    /// Keeps the device unavailable, shared or not, until `sessions` (an earlier fleet
    /// connection's) has finished cleaning up after it under the alias `alias`.
    func holdBack(_ localID: DeviceID, cleanedUpAs alias: String, by sessions: DeviceSessions) {
        let alias = DeviceID(alias)
        state.withLock { $0.cleaning[localID] = alias }
        Task { [weak self] in
            guard await sessions.finishedCleanup(of: alias.rawValue) else { return }
            self?.state.withLock { state in
                if state.cleaning[localID] == alias { state.cleaning[localID] = nil }
            }
        }
    }

    func remoteID(for localID: String) -> String? {
        state.withLock { state in
            let key = DeviceID(localID)
            return state.virtual.contains(key) ? localID : state.grants[key]?.alias.id.rawValue
        }
    }

    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        guard let grant = state.withLock({ $0.grants.values.first { $0.alias.id == id } }) else { throw USBGrant.ended }
        let session = try await grant.perform { try await self.registry.session(for: grant.local.id) }
        guard grant.permits(session) else { throw USBGrant.ended }
        return FleetUSBSession(grant: grant, session: session)
    }
}

private final class USBGrant: Sendable {
    static let ended = RemoteRefusal("The Mac is no longer sharing this USB device.")
    let local: DeviceDescriptor
    let alias: DeviceDescriptor
    private let valid = Mutex(true)
    private let revoked = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)

    init(_ device: DeviceDescriptor, backendID: String) {
        local = device
        let identifiers = [device.id.rawValue, device.serialNumber].compactMap { $0 }.filter { !$0.isEmpty }
        let model = device.modelName.isEmpty || identifiers.contains(where: { device.modelName.localizedCaseInsensitiveContains($0) })
            ? "USB Device" : device.modelName
        alias = DeviceDescriptor(
            id: DeviceID("usb-\(UUID().uuidString)"), name: model, kind: .physical, platform: device.platform,
            osVersion: device.osVersion, modelName: model, state: .booted, backendID: backendID,
            connection: .usb, formFactor: device.formFactor
        )
    }

    func revoke() {
        valid.withLock { $0 = false }
        revoked.finish()
    }

    func permits(_ session: any DeviceSession) -> Bool {
        let device = session.device
        return device.id == local.id && device.backendID == local.backendID && device.platform == local.platform
            && device.serialNumber == local.serialNumber && device.modelIdentifier == local.modelIdentifier
            && device.kind == .physical && device.isBooted && device.connection == .usb && valid.withLock { $0 }
    }

    func perform<Value: Sendable>(_ operation: () async throws -> Value) async throws -> Value {
        guard valid.withLock({ $0 }) else { throw Self.ended }
        let value: Value
        do {
            value = try await operation()
        } catch {
            throw RemoteRefusal("The USB device could not complete the request. Check its connection and control setup on the Mac.")
        }
        guard valid.withLock({ $0 }) else { throw Self.ended }
        return value
    }

    /// - Parameter count: How many of the newest values wait for a consumer that is busy.
    func forward<Value: Sendable>(
        _ upstream: @autoclosure () -> AsyncStream<Value>, from session: any DeviceSession, keeping count: Int = 1
    ) -> AsyncStream<Value> {
        guard permits(session) else { return AsyncStream { $0.finish() } }
        let source = upstream()
        let (stream, continuation) = AsyncStream<Value>.makeStream(bufferingPolicy: .bufferingNewest(count))
        let relay = Task {
            defer { continuation.finish() }
            for await value in source {
                guard !Task.isCancelled, permits(session) else { return }
                continuation.yield(value)
            }
        }
        let stop = Task {
            for await _ in revoked.stream() {}
            relay.cancel()
            continuation.finish()
        }
        continuation.onTermination = { _ in relay.cancel(); stop.cancel() }
        return stream
    }
}

private final class FleetUSBDisplay: DeviceDisplay {
    let grant: USBGrant
    let session: any DeviceSession
    let source: any DeviceDisplay

    init(grant: USBGrant, session: any DeviceSession, source: any DeviceDisplay) {
        self.grant = grant
        self.session = session
        self.source = source
    }

    var info: DisplayInfo { source.info }
    var latestFrame: DisplayFrame? { grant.permits(session) ? source.latestFrame : nil }
    func frames() -> AsyncStream<DisplayFrame> { grant.forward(source.frames(), from: session) }
    func frames(keeping count: Int) -> AsyncStream<DisplayFrame> {
        grant.forward(source.frames(keeping: count), from: session, keeping: count)
    }
}

private final class FleetUSBSession: RevocableRemoteSession {
    let grant: USBGrant
    let session: any DeviceSession
    private let current = Mutex<FleetUSBDisplay?>(nil)

    init(grant: USBGrant, session: any DeviceSession) {
        self.grant = grant
        self.session = session
    }

    var device: DeviceDescriptor { grant.alias }
    var remoteAccessAllowed: Bool { grant.permits(session) }
    var capabilities: DeviceCapabilities {
        session.capabilities.intersection([.display, .keyboard, .touch, .multiTouch, .hardwareButtons, .rotation])
    }
    var display: (any DeviceDisplay)? {
        guard remoteAccessAllowed, let source = session.display else { return nil }
        return current.withLock { current in
            if current?.source !== source { current = FleetUSBDisplay(grant: grant, session: session, source: source) }
            return current
        }
    }

    var orientation: DeviceOrientation { remoteAccessAllowed ? session.orientation : .portrait }
    func orientationUpdates() -> AsyncStream<DeviceOrientation> { grant.forward(session.orientationUpdates(), from: session) }
    func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> { grant.forward(session.activeDisplayUpdates(), from: session) }

    private func perform<Value: Sendable>(_ operation: () async throws -> Value) async throws -> Value {
        guard remoteAccessAllowed else { throw USBGrant.ended }
        let value = try await grant.perform(operation)
        guard remoteAccessAllowed else { throw USBGrant.ended }
        return value
    }

    func screenshot() async throws -> Screenshot { try await perform { try await session.screenshot() } }
    func setOrientation(_ orientation: DeviceOrientation) async throws {
        try await perform { try await session.setOrientation(orientation) }
    }
    func sendLiveTouches(_ touches: [TouchPoint]) async throws {
        try await perform { try await session.sendLiveTouches(touches) }
    }
    func typeText(_ text: String) async throws { try await perform { try await session.typeText(text) } }
    func press(_ keystroke: Keystroke) async throws { try await perform { try await session.press(keystroke) } }
    func pressButton(_ button: HardwareButton) async throws { try await perform { try await session.pressButton(button) } }
}
