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
    private(set) var isEnabled: Bool
    private var feeds: [String: SoundFeed] = [:]
    /// Starting captures, so a second listener waits for the first start rather than making one.
    private var starting: [String: Task<SoundFeed?, Never>] = [:]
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
        var gate: SoundGate
        var changed: @Sendable () -> Void
    }

    init(
        registry: DeviceRegistry,
        enabled: Bool,
        keepsHeldSimulatorsMuted: Bool,
        now: @escaping @Sendable () -> UInt64 = { RemoteClock.nowMicros() },
        makeEncoder: @escaping @Sendable () throws -> any SoundEncoding = { try OpusSoundEncoder() }
    ) {
        self.registry = registry
        self.isEnabled = enabled
        self.keepsHeldSimulatorsMuted = keepsHeldSimulatorsMuted
        self.now = now
        self.makeEncoder = makeEncoder
    }

    // MARK: The switch

    /// Turns device sound on or off. Off stops every capture at once (simulators play on the Mac
    /// again) and tells every client that asked.
    func setEnabled(_ enabled: Bool) async {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        unavailable.removeAll()
        permissionMissing = nil
        if !enabled {
            for task in starting.values { task.cancel() }
            for feed in feeds.values { await feed.capture.stop() }
            feeds.removeAll()
            for id in clients.keys {
                clients[id]?.deviceID = nil
                clients[id]?.gate.clear()
            }
        } else {
            for deviceID in held { await keep(deviceID) }
        }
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
    func listen(_ client: UUID, to deviceID: String?) async -> String? {
        guard var entry = clients[client] else { return nil }
        let previous = entry.deviceID
        if previous != deviceID {
            entry.deviceID = nil
            entry.gate.clear()
            clients[client] = entry
            if let previous { await leave(previous, client) }
        }
        guard let deviceID else {
            entry.changed()
            return nil
        }
        guard isEnabled else { return nil }
        guard let feed = await feed(for: deviceID) else {
            clients[client]?.changed()
            return unavailable[deviceID] ?? permissionMissing ?? Wording.noCapture
        }
        // The client may have gone, or turned to another device, while the capture started.
        guard clients[client] != nil, feeds[deviceID] === feed else { return Wording.noCapture }
        clients[client]?.deviceID = deviceID
        feed.add(client, gate: entry.gate)
        clients[client]?.changed()
        return nil
    }

    /// The client left: its capture stops if nobody else listens.
    func unregister(_ client: UUID) async {
        guard let entry = clients.removeValue(forKey: client) else { return }
        if let deviceID = entry.deviceID { await leave(deviceID, client) }
    }

    private func leave(_ deviceID: String, _ client: UUID) async {
        guard let feed = feeds[deviceID] else { return }
        feed.remove(client)
        await stopIfUnused(deviceID)
    }

    private func stopIfUnused(_ deviceID: String) async {
        guard let feed = feeds[deviceID], feed.listenerCount == 0 else { return }
        if held.contains(deviceID) && feed.capture.mutesTheMac { return }
        feeds[deviceID] = nil
        await feed.capture.stop()
    }

    // MARK: Sessions

    /// The devices someone holds now, on a Mac that keeps sessions. A held simulator stays
    /// captured, and so silent on the Mac, until nobody holds it and nobody listens.
    func hold(_ deviceIDs: Set<String>) async {
        guard keepsHeldSimulatorsMuted else { return }
        let released = held.subtracting(deviceIDs)
        let added = deviceIDs.subtracting(held)
        held = deviceIDs
        for deviceID in released { await stopIfUnused(deviceID) }
        guard isEnabled else { return }
        for deviceID in added { await keep(deviceID) }
    }

    private func keep(_ deviceID: String) async {
        guard let device = await registry.devices().first(where: { $0.id.rawValue == deviceID }),
              device.kind == .simulator, device.isBooted
        else { return }
        _ = await feed(for: deviceID)
    }

    // MARK: Captures

    private func feed(for deviceID: String) async -> SoundFeed? {
        if let feed = feeds[deviceID] { return feed }
        if let task = starting[deviceID] { return await task.value }
        let task = Task { await self.startFeed(deviceID) }
        starting[deviceID] = task
        let feed = await task.value
        starting[deviceID] = nil
        return feed
    }

    private func startFeed(_ deviceID: String) async -> SoundFeed? {
        guard let device = await registry.devices().first(where: { $0.id.rawValue == deviceID }) else {
            unavailable[deviceID] = Wording.notRunning
            return nil
        }
        if device.kind == .physical {
            unavailable[deviceID] = Wording.realDevice
            return nil
        }
        guard device.isBooted else {
            unavailable[deviceID] = "\(device.name) is not running."
            return nil
        }
        let capture: any DeviceSoundCapture
        do {
            let session = try await registry.session(for: device.id)
            guard let made = session.makeSoundCapture() else {
                unavailable[deviceID] = session.soundUnavailable ?? Wording.noCapture
                return nil
            }
            capture = made
        } catch {
            unavailable[deviceID] = error.localizedDescription
            return nil
        }
        let feed = SoundFeed(deviceID: deviceID, capture: capture, now: now, makeEncoder: makeEncoder)
        do {
            try await capture.start(
                deliver: { [weak feed] samples in feed?.deliver(samples) },
                ended: { [weak self] error in
                    Task { await self?.ended(deviceID, feed: feed, error: error) }
                }
            )
        } catch {
            record(error, for: deviceID, mutes: capture.mutesTheMac)
            return nil
        }
        guard isEnabled, !Task.isCancelled else {
            await capture.stop()
            return nil
        }
        if capture.mutesTheMac { permissionMissing = nil }
        unavailable[deviceID] = nil
        feeds[deviceID] = feed
        return feed
    }

    /// The capture ended without being stopped: its listeners are told why.
    private func ended(_ deviceID: String, feed: SoundFeed, error: (any Error)?) async {
        guard feeds[deviceID] === feed else { return }
        feeds[deviceID] = nil
        record(error ?? SoundCaptureError.unavailable("\(Wording.noCapture)"), for: deviceID, mutes: feed.capture.mutesTheMac)
        for (id, client) in clients where client.deviceID == deviceID {
            clients[id]?.deviceID = nil
            client.gate.clear()
        }
        notifyAll()
    }

    private func record(_ error: any Error, for deviceID: String, mutes: Bool) {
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

    /// The devices have changed: what stopped forgets why it gave no sound, and its capture ends;
    /// a held simulator that has started is captured from now on, as one held while running is.
    func devicesChanged(_ devices: [DeviceDescriptor]) async {
        let booted = Set(devices.filter(\.isBooted).map(\.id.rawValue))
        for deviceID in Array(unavailable.keys) where !booted.contains(deviceID) {
            unavailable[deviceID] = nil
        }
        for (deviceID, feed) in feeds where !booted.contains(deviceID) {
            feeds[deviceID] = nil
            await feed.capture.stop()
            for (id, client) in clients where client.deviceID == deviceID {
                clients[id]?.deviceID = nil
                client.gate.clear()
            }
        }
        if isEnabled {
            for deviceID in held where booted.contains(deviceID) && feeds[deviceID] == nil
                && starting[deviceID] == nil && unavailable[deviceID] == nil {
                await keep(deviceID)
            }
        }
        notifyAll()
    }

    /// What a client is told about a device's sound, before the rule that only the holder hears.
    func status(of device: DeviceDescriptor, for client: UUID) -> SoundStatus {
        let deviceID = device.id.rawValue
        if device.kind == .physical { return .unavailable(reason: Wording.realDevice) }
        if let reason = unavailable[deviceID] { return .unavailable(reason: reason) }
        if clients[client]?.deviceID == deviceID, feeds[deviceID]?.has(client) == true {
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
