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
        let hub = server.deviceSound
        if !soundAsked {
            soundAsked = true
            await hub.register(id, gate: soundGate, changed: { [weak self] in
                Task { await self?.sendSoundStatus() }
            })
        }
        var target = deviceID
        if let deviceID, !(await mayHear(deviceID)) { target = nil }
        let refusal = await hub.listen(id, to: target)
        if let refusal, let target { server.log("sound: \(target) gives none: \(refusal)") }
        await sendSoundStatus()
    }

    /// Whether this client may hear the device: always without sessions; under them, only when
    /// its person holds it. Listening counts as looking: a free device becomes theirs, as a
    /// stream makes it.
    private func mayHear(_ deviceID: String) async -> Bool {
        guard let sessions = server.deviceSessions else { return true }
        guard let clientID, let person = server.sessionPerson(forClient: clientID) else { return false }
        guard await sessions.open(id, deviceID, for: .view) == nil else { return false }
        guard case .person(let holder)? = await sessions.state(of: deviceID)?.holder else { return false }
        return holder.key == person.key
    }

    /// Tells the client the sound of every booted device, if it asked.
    func sendSoundStatus() async {
        guard soundAsked, !isClosed else { return }
        let hub = server.deviceSound
        guard await hub.isEnabled else {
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
        link.send(.deviceSound(enabled: true, devices: statuses))
    }

    /// The device sessions changed: a listener who no longer holds their device stops hearing it.
    func soundSessionsChanged() async {
        guard soundAsked else { return }
        let hub = server.deviceSound
        if let deviceID = await hub.listening(id), !(await stillHolds(deviceID)) {
            await hub.listen(id, to: nil)
        }
        await sendSoundStatus()
    }

    private func stillHolds(_ deviceID: String) async -> Bool {
        guard let sessions = server.deviceSessions else { return true }
        guard let clientID, let person = server.sessionPerson(forClient: clientID),
              case .person(let holder)? = await sessions.state(of: deviceID)?.holder
        else { return false }
        return holder.key == person.key
    }

    private static func isUnavailable(_ status: SoundStatus) -> Bool {
        if case .unavailable = status { return true }
        return false
    }
}
#endif
