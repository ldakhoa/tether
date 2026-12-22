#if os(macOS)
import Foundation
import TetherCore

extension DeviceSessions {
    /// Sessions over the devices of `registry`: they follow its devices, and shut down through it
    /// a simulator or emulator a session started.
    public static func serving(
        _ registry: DeviceRegistry, grace: TimeInterval = defaultGrace, clock: any SessionClock = SystemSessionClock(),
        fleetAgentsOnly: Bool = false, afterSingleUse: (@Sendable () -> Void)? = nil,
        admission: SessionAdmission = SessionAdmission(),
        shutdownStore: SessionShutdownStore? = nil,
        deviceScope: @escaping @Sendable (String) -> SessionDeviceScope = { _ in .full }
    ) async -> DeviceSessions {
        var admission = admission
        admission.places = SessionPlaces(registry.capacity)
        let sessions = DeviceSessions(
            grace: grace, clock: clock, fleetAgentsOnly: fleetAgentsOnly, afterSingleUse: afterSingleUse,
            admission: admission, shutdownStore: shutdownStore, deviceScope: deviceScope
        ) { _ in throw SessionRefusal.notHeld }
        let updates = registry.deviceUpdates()
        await sessions.updateRegistry(targets(in: registry))
        await sessions.followRegistry(updates, registry: registry)
        return sessions
    }

    private static func targets(in registry: DeviceRegistry) async -> [RegistryTarget] {
        await registry.registeredDevices().map { device, token, current in
            RegistryTarget(device: SessionDevice(device), token: token, current: current) {
                try await registry.shutdown(device.id, requiring: token)
            }
        }
    }

    private func followRegistry(_ updates: AsyncStream<[DeviceDescriptor]>, registry: DeviceRegistry) {
        following?.cancel()
        following = Task { [weak self] in
            for await _ in updates {
                let snapshot = await Self.targets(in: registry)
                guard !Task.isCancelled else { return }
                await self?.updateRegistry(snapshot)
            }
        }
    }
}

extension SessionPlaces {
    /// The places the device registry counts.
    public init(_ capacity: DeviceCapacity) {
        self.init()
        limit = { capacity.limit(starting: $0).flatMap(StartWaitReason.init) }
        take = { capacity.take($0, token: $1).flatMap(StartWaitReason.init) }
        giveBack = { capacity.giveBack($0, token: $1) }
        weight = { capacity.weight(of: $0) }
        startsAtOnce = capacity.settings.startsAtOnce
        report = { capacity.report() }
        let weights = capacity.settings.weights
        if weights != CapacitySettings.standardWeights {
            func count(_ quarters: Int) -> String { (Double(quarters) / 4).formatted(.number.locale(Locale(identifier: "en_US_POSIX"))) }
            weightNote = "a simulator counts as \(count(weights.ios)), a slim one as \(count(weights.slim)) "
                + "and an Android emulator as \(count(weights.android))"
        }
    }
}

extension StartWaitReason {
    /// The agents' cap is not a wait: a start over it is refused at once.
    init?(_ limit: StartLimit) {
        self.init(rawValue: limit.rawValue)
    }
}

extension SessionDevice {
    public init(_ device: DeviceDescriptor) {
        self.init(
            id: device.id.rawValue, name: device.name,
            isRunning: device.state == .booted || device.state == .booting,
            isReal: device.kind == .physical,
            isStarting: device.state == .booting,
            isEmulator: device.kind == .emulator && device.platform == .android
        )
    }
}
#endif
