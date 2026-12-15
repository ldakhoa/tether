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
        ) { deviceID in
            try await registry.shutdown(DeviceID(deviceID))
        }
        let updates = registry.deviceUpdates()
        let (stream, continuation) = AsyncStream<[SessionDevice]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let relay = Task {
            for await devices in updates { continuation.yield(devices.map(SessionDevice.init)) }
            continuation.finish()
        }
        continuation.onTermination = { _ in relay.cancel() }
        await sessions.update(devices: registry.devices().map(SessionDevice.init))
        await sessions.follow(stream)
        return sessions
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
