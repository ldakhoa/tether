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
