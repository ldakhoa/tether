#if os(macOS)
import Foundation
import TetherCore
import TetherRemoteKit

/// The device sound a host sends to the clients that ask for it (protocol version 11).
///
/// Off by default (`defaultEnabled`): with the switch off nothing is captured, so macOS never asks
/// for a permission. With it on, a device's capture starts when the first client listens to it
/// and stops when the last one leaves. On a Mac that keeps one person per device, a simulator is
/// also captured, and so kept off the Mac's speakers, the whole time someone holds it, whether or
/// not they listen: a Mac in an office must not play a device out loud. On a Mac without
/// sessions, a simulator nobody listens to plays on the Mac as it always has.
public actor DeviceSoundHub {
    /// Whether a host has device sound on unless told otherwise.
    public static let defaultEnabled = false

    /// Sentences the page shows, and the host's start prints.
    public enum Wording {
        public static let realDevice = "Tether does not capture the sound of a real device."
        public static let noCapture = "Tether cannot capture this device's sound."
        public static let notRunning = "The device is not running."
        public static let encoderMissing = "This Mac could not start its sound encoder."
    }

    private let registry: DeviceRegistry
    /// Whether simulators are held muted while a session holds them (`hold`).
    public nonisolated let keepsHeldSimulatorsMuted: Bool
    private let now: @Sendable () -> UInt64
    private let makeEncoder: @Sendable () throws -> any SoundEncoding
    private var enabled: Bool
    private var serving = true
    var isEnabled: Bool { enabled && serving }
    private var devices: [String: DeviceDescriptor]?
    private var feeds: [String: SoundFeed] = [:]
    private var changes: [String: Task<Void, Never>] = [:]
    /// What each client listens to, and how to tell it about changes.
    private var clients: [UUID: Client] = [:]
    /// Devices whose capture is kept while a session holds them.
    private var held: Set<String> = []
    /// Why a device gave no sound when last asked, until it stops or the switch changes.
    private var unavailable: [String: String] = [:]
    /// Set when a capture that needs macOS's permission was refused; cleared by one that starts.
    private var permissionMissing: String?

    private struct Client {
        var deviceID: String?
        var access: SessionAccessGrant?
        var gate: SoundGate
        var changed: @Sendable () -> Void

        func wants(_ deviceID: String) -> Bool {
            self.deviceID == deviceID && access?.isValid != false
        }
    }

    init(
        registry: DeviceRegistry,
        enabled: Bool,
        keepsHeldSimulatorsMuted: Bool,
        now: @escaping @Sendable () -> UInt64 = { RemoteClock.nowMicros() },
        makeEncoder: @escaping @Sendable () throws -> any SoundEncoding = { try OpusSoundEncoder() }
    ) {
        self.registry = registry
        self.enabled = enabled
        self.keepsHeldSimulatorsMuted = keepsHeldSimulatorsMuted
        self.now = now
        self.makeEncoder = makeEncoder
    }

    // MARK: The switch

    /// Turns device sound on or off. Off stops every capture at once (simulators play on the Mac
    /// again) and tells every client that asked.
    func setEnabled(_ enabled: Bool) async {
        guard enabled != self.enabled else { return }
        self.enabled = enabled
        await applySwitch()
    }

    func setServing(_ serving: Bool) async {
        guard self.serving != serving else { return }
        self.serving = serving
        await applySwitch()
    }

    private func applySwitch() async {
        unavailable.removeAll()
        permissionMissing = nil
        if !isEnabled {
            for id in clients.keys { detach(id) }
        }
        await reconcile(held.union(feeds.keys).union(changes.keys))
        notifyAll()
    }

    // MARK: Clients

    /// A client that asked about sound (`Listen`), told of every change from now on.
    func register(_ client: UUID, gate: SoundGate, changed: @escaping @Sendable () -> Void) {
        if clients[client] == nil { clients[client] = Client(deviceID: nil, gate: gate, changed: changed) }
    }

    /// The client listens to `deviceID`, or to nothing. A client listens to one device at a time.
    /// Returns the reason it cannot, or nil once packets are on their way.
    @discardableResult
    func listen(_ client: UUID, to deviceID: String?, access: SessionAccessGrant? = nil) async -> String? {
        guard let entry = clients[client] else { return nil }
        let previous = entry.deviceID
        if previous != deviceID || entry.access !== access { detach(client) }
        var affected = Set([previous].compactMap { $0 })
        if let deviceID, isEnabled, access?.isValid ?? !keepsHeldSimulatorsMuted {
            clients[client]?.deviceID = deviceID
            clients[client]?.access = access
            unavailable[deviceID] = nil
            affected.insert(deviceID)
        }
        await reconcile(affected)
        guard let deviceID, clients[client]?.wants(deviceID) == true, feeds[deviceID] == nil else { return nil }
        if unavailable[deviceID] != nil || permissionMissing != nil { detach(client) }
        return unavailable[deviceID] ?? permissionMissing ?? Wording.notRunning
    }

    /// The client left: its capture stops if nobody else listens.
    func unregister(_ client: UUID) async {
        let previous = clients[client]?.deviceID
        detach(client)
        clients[client] = nil
        if let previous { await reconcile([previous]) }
    }

    private func detach(_ client: UUID) {
        guard let deviceID = clients[client]?.deviceID else { return }
        feeds[deviceID]?.remove(client)
        clients[client]?.deviceID = nil
        clients[client]?.access = nil
    }

    // MARK: Sessions

    /// The devices someone holds now, on a Mac that keeps sessions. A held simulator stays
    /// captured, and so silent on the Mac, until nobody holds it and nobody listens.
    func hold(_ deviceIDs: Set<String>) async {
        guard keepsHeldSimulatorsMuted else { return }
        var affected = held.symmetricDifference(deviceIDs)
        held = deviceIDs
        for (id, client) in clients where client.access?.isValid == false {
            if let deviceID = client.deviceID { affected.insert(deviceID) }
            detach(id)
        }
        await reconcile(affected)
        notifyAll()
    }

    // MARK: Captures

    private func needed(_ deviceID: String) -> Bool {
        guard isEnabled, let device = devices?[deviceID], device.isBooted, device.kind != .physical else { return false }
        return (device.kind == .simulator && held.contains(deviceID)) || clients.values.contains { $0.wants(deviceID) }
    }

    private func attachListeners(to feed: SoundFeed) {
        for (id, client) in clients where client.wants(feed.deviceID) {
            feed.add(id, gate: client.gate, access: client.access)
        }
    }

    private func reconcile(_ ids: Set<String>, replacing: Bool = false) async {
        guard !ids.isEmpty else { return }
        if devices == nil, isEnabled {
            let snapshot = await registry.devices()
            if devices == nil { devices = Self.index(snapshot) }
        }
        var pending: [Task<Void, Never>] = []
        for deviceID in ids {
            let wanted = needed(deviceID)
            let previous = changes[deviceID]
            if wanted && !replacing {
                if let feed = feeds[deviceID] {
                    attachListeners(to: feed)
                    continue
                }
                if let previous {
                    pending.append(previous)
                    continue
                }
                if unavailable[deviceID] != nil { continue }
            }
            let old = feeds.removeValue(forKey: deviceID)
            old?.disconnect()
            guard wanted || old != nil || previous != nil else { continue }
            previous?.cancel()
            let task = Task {
                await previous?.value
                await old?.capture.stop()
                if !Task.isCancelled, needed(deviceID), let device = devices?[deviceID] {
                    await startFeed(device)
                }
                if !Task.isCancelled { changes[deviceID] = nil }
            }
            changes[deviceID] = task
            pending.append(task)
        }
        for task in pending { await task.value }
    }

    private func startFeed(_ device: DeviceDescriptor) async {
        let deviceID = device.id.rawValue
        let capture: any DeviceSoundCapture
        do {
            let session = try await registry.session(for: device.id)
            guard !Task.isCancelled, needed(deviceID) else { return }
            guard let made = session.makeSoundCapture() else {
                unavailable[deviceID] = session.soundUnavailable ?? Wording.noCapture
                return
            }
            capture = made
        } catch {
            if !Task.isCancelled { unavailable[deviceID] = error.localizedDescription }
            return
        }
        let feed = SoundFeed(deviceID: deviceID, capture: capture, now: now, makeEncoder: makeEncoder)
        do {
            try await capture.start(
                deliver: { [weak feed] samples in feed?.deliver(samples) },
                ended: { [weak self, weak feed] error in
                    guard let feed else { return }
                    Task { await self?.ended(deviceID, feed: feed, error: error) }
                }
            )
        } catch {
            if !Task.isCancelled { record(error, for: deviceID) }
            await capture.stop()
            return
        }
        guard !Task.isCancelled, needed(deviceID) else {
            await capture.stop()
            return
        }
        if capture.mutesTheMac { permissionMissing = nil }
        unavailable[deviceID] = nil
        feeds[deviceID] = feed
        attachListeners(to: feed)
    }

    /// The capture ended without being stopped: its listeners are told why.
    private func ended(_ deviceID: String, feed: SoundFeed, error: (any Error)?) async {
        await changes[deviceID]?.value
        guard feeds[deviceID] === feed else { return }
        feed.disconnect()
        feeds[deviceID] = nil
        record(error ?? SoundCaptureError.unavailable(Wording.noCapture), for: deviceID)
        for (id, client) in clients where client.deviceID == deviceID { detach(id) }
        notifyAll()
    }

    private func record(_ error: any Error, for deviceID: String) {
        switch error as? SoundCaptureError {
        case .permissionMissing(let sentence)?:
            permissionMissing = sentence
        case .unavailable(let sentence)?:
            unavailable[deviceID] = sentence
        case nil:
            unavailable[deviceID] = error.localizedDescription
        }
    }

    // MARK: Status

    private static func index(_ devices: [DeviceDescriptor]) -> [String: DeviceDescriptor] {
        Dictionary(devices.map { ($0.id.rawValue, $0) }, uniquingKeysWith: { first, _ in first })
    }

    func sessionClosed(_ deviceID: String) async {
        guard isEnabled else { return }
        unavailable[deviceID] = nil
        await reconcile([deviceID], replacing: true)
        notifyAll()
    }

    /// The devices have changed: what stopped forgets why it gave no sound, and its capture ends;
    /// a held simulator that has started is captured from now on, as one held while running is.
    func devicesChanged(_ devices: [DeviceDescriptor]) async {
        let previous = self.devices ?? [:]
        let current = Self.index(devices)
        self.devices = current
        guard isEnabled else { return }
        let changed = Set(previous.keys).union(current.keys).filter { previous[$0]?.isBooted != current[$0]?.isBooted }
        for deviceID in changed { unavailable[deviceID] = nil }
        for (id, client) in clients {
            if let deviceID = client.deviceID, current[deviceID] == nil { detach(id) }
        }
        await reconcile(changed)
        notifyAll()
    }

    /// What a client is told about a device's sound, before the rule that only the holder hears.
    func status(of device: DeviceDescriptor, for client: UUID) -> SoundStatus {
        let deviceID = device.id.rawValue
        if device.kind == .physical { return .unavailable(reason: Wording.realDevice) }
        if let reason = unavailable[deviceID] { return .unavailable(reason: reason) }
        if clients[client]?.wants(deviceID) == true, feeds[deviceID]?.has(client) == true {
            return .playing(codec: .opus, sampleRate: UInt32(SoundFormat.sampleRate), channels: UInt8(SoundFormat.channels))
        }
        if device.kind == .simulator, let permissionMissing { return .permissionMissing(reason: permissionMissing) }
        return .available
    }

    /// The device the client listens to, if any.
    func listening(_ client: UUID) -> String? {
        clients[client]?.deviceID
    }

    /// Devices whose capture runs now, for tests and the host's log.
    var capturing: Set<String> { Set(feeds.keys) }

    private func notifyAll() {
        for client in clients.values { client.changed() }
    }
}
#endif
