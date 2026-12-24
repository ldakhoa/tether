import Foundation
import TetherCore

/// Closing a device while the Mac shuts it down or deletes it by itself, or for the person at it.
extension DeviceSessions {
    /// Whether nobody holds, shows, starts or waits for the device here, and nothing is left to
    /// clean up after its last session.
    func isUnused(_ deviceID: String) -> Bool {
        isSettled(deviceID) && holds[deviceID] == nil
            && !connections.values.contains { $0.shows(deviceID) || $0.previews.contains(deviceID) }
    }

    /// Whether the device is neither starting nor still being cleaned up.
    private func isSettled(_ deviceID: String) -> Bool {
        guard registrationCurrent(deviceID), let device = devices[deviceID], !device.isReal, !device.isStarting,
              cleanupRefusal(deviceID) == nil, activeStarts[deviceID] == nil else { return false }
        return !waitingStarts.values.contains { $0.deviceID == deviceID }
    }

    public func isFree(_ deviceID: String) -> Bool { isUnused(deviceID) }

    /// Who uses the device or what goes on with it, for the person at the Mac. Nil when nothing does.
    public func use(of deviceID: String) -> DeviceUse? {
        guard devices[deviceID] != nil, !isUnused(deviceID) else { return nil }
        if let hold = holds[deviceID] {
            let id = hold.useID.uuidString
            guard let person = hold.holder.person else { return DeviceUse("held by an agent", id: id) }
            return DeviceUse(hold.waitingUntil == nil ? "held by \(person.name)" : "kept for \(person.name)", id: id)
        }
        if cleanupRefusal(deviceID) != nil { return DeviceUse("being cleaned up after its last session", id: "cleanup") }
        // Watching a device takes it from nobody, so it is one use, whoever watches.
        return isSettled(deviceID) ? DeviceUse("shown in a browser", id: "shown") : DeviceUse("starting", id: "starting")
    }

    /// Runs `perform` while nobody can take the device: every claim and start is refused as for a
    /// device that shuts down, and the hub is told it is unavailable. Throws `DeviceKept.inUse`
    /// when somebody uses it, in the same turn that would have closed it. The use `ending` names
    /// (`DeviceUse.id`) ends first and what it left running is stopped, but no other one does:
    /// `DeviceKept.takenOver`. A device that starts or is still being cleaned up is refused all the
    /// same.
    public func whileUnused(
        _ deviceID: String, ending useID: String? = nil, perform: @Sendable () async throws -> Void
    ) async throws {
        guard useID == nil ? isUnused(deviceID) : isSettled(deviceID) else { throw DeviceKept.inUse }
        if let useID, let current = use(of: deviceID), current.id != useID { throw DeviceKept.takenOver }
        guard idling.insert(deviceID).inserted else { throw DeviceKept.inUse }
        // An answer the hub gave to an earlier attempt says nothing about this one.
        unwantedAtHub.remove(deviceID)
        publishCleanup()
        defer {
            idling.remove(deviceID)
            unwantedAtHub.remove(deviceID)
            publishCleanup()
        }
        if useID != nil { try await endUse(of: deviceID) }
        let before = devices[deviceID]
        try await perform()
        // The registry stream can lag: the next grant must know that the device is off.
        if let before, before.isRunning, devices[deviceID] == before {
            devices[deviceID] = SessionDevice(
                id: deviceID, name: before.name, isRunning: false, isReal: false, isEmulator: before.isEmulator
            )
        }
    }

    /// Ends the session on a device that is closed already, so nobody takes it in between. Returns
    /// once its cleanup is done and, when the session had started the device, the device is off.
    private func endUse(of deviceID: String) async throws {
        guard let hold = holds[deviceID] else { return }
        let person = hold.holder.person
        let showing = connections.values.filter { $0.person.key == person?.key && $0.shows(deviceID) }
        if let person { stopShowing(deviceID, to: person) }
        let reason = "The person at the Mac shut down \(name(of: deviceID))."
        end(deviceID, reason: nil, telling: reason)
        await tellLost(deviceID, to: showing, reason: reason)
        settle()
        await finishCleanup(deviceID)
        await shutdowns[deviceID]?.value
        guard holds[deviceID] == nil, cleanupRefusal(deviceID, closing: true) == nil else { throw DeviceKept.failed }
    }

    /// The devices the hub said nobody holds or waits for, in answer to a report in which this Mac
    /// called them unavailable.
    public func setUnwantedAtHub(_ devices: Set<String>) {
        unwantedAtHub = devices.intersection(idling)
    }

    /// Whether the hub confirms, for the device `whileUnused` closed, that nobody waits for it
    /// there. No answer within `limit`, from an older hub or without a connection, is not a yes.
    public func hubConfirmsUnwanted(_ deviceID: String, within limit: Duration = .seconds(15)) async -> Bool {
        let deadline = ContinuousClock.now + limit
        while !Task.isCancelled {
            if unwantedAtHub.contains(deviceID) { return true }
            guard ContinuousClock.now < deadline else { return false }
            try? await Task.sleep(for: .milliseconds(50))
        }
        return false
    }
}
