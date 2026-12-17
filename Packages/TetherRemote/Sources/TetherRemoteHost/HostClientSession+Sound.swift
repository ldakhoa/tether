#if os(macOS)
import Foundation
import TetherCore
import TetherRemoteKit

/// A device's sound for one connection (protocol version 11). A client hears nothing it did not
/// ask for: the first `Listen` registers it with the host's `DeviceSoundHub`, which from then on
/// sends it the sound of each booted device as a `DeviceSound` status, and packets of the one
/// device it listens to. Under one person per device only the holder hears: someone watching
/// another person's device is told so, and a listener who loses the device stops hearing it.
extension HostClientSession {
    func listen(to deviceID: String?) async {
        guard !isClosed else { return }
        let hub = server.deviceSound
        if !soundAsked {
            soundAsked = true
            await hub.register(id, gate: soundGate, changed: { [weak self] in
                Task { await self?.sendSoundStatus() }
            })
        }
        var target: String?
        var access: SessionAccessGrant?
        if let deviceID, await hub.isEnabled,
           await registry.devices().contains(where: { $0.id.rawValue == deviceID && $0.isBooted && $0.kind != .physical }), !isClosed {
            if let sessions = server.deviceSessions {
                access = await sessions.openSound(id, deviceID)
                if access != nil { target = deviceID }
            } else {
                target = deviceID
            }
        }
        let refusal = await hub.listen(id, to: target, access: access)
        if let refusal, let target { server.log("sound: \(target) gives none: \(refusal)") }
        await sendSoundStatus()
    }

    /// Tells the client the sound of every booted device, if it asked.
    func sendSoundStatus() async {
        guard soundAsked, !isClosed else { return }
        soundReportNumber &+= 1
        let reportNumber = soundReportNumber
        let hub = server.deviceSound
        guard await hub.isEnabled else {
            guard !isClosed, reportNumber == soundReportNumber else { return }
            link.send(.deviceSound(enabled: false, devices: []))
            return
        }
        let devices = await registry.devices().filter(\.isBooted)
        let person = clientID.flatMap { server.sessionPerson(forClient: $0) }
        var statuses: [RemoteDeviceSound] = []
        for device in devices {
            var status = await hub.status(of: device, for: id)
            if let sessions = server.deviceSessions, !Self.isUnavailable(status) {
                switch await sessions.state(of: device.id.rawValue)?.holder {
                case .person(let holder)? where holder.key == person?.key: break
                case nil: break
                default: status = .heldByOther
                }
            }
            statuses.append(RemoteDeviceSound(deviceId: device.id.rawValue, status: status))
        }
        guard !isClosed, reportNumber == soundReportNumber else { return }
        link.send(.deviceSound(enabled: true, devices: statuses))
    }

    private static func isUnavailable(_ status: SoundStatus) -> Bool {
        if case .unavailable = status { return true }
        return false
    }
}
#endif
