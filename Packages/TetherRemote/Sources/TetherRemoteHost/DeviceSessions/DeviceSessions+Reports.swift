import Foundation
import TetherCore

/// What a fleet hub is told about the devices of a Mac, beside their list.
public enum DeviceReport: Sendable, Equatable {
    /// A device stopped. `during` is the session that held it when it stopped by itself; it is
    /// nil for a device nobody held, and for a stop Tether was asked for.
    case stopped(DeviceStop, during: UUID?)
    case tier(DeviceID, SimulatorServiceTier.Name)
    case tierRefused(DeviceID, SimulatorServiceTier.Name)
    /// Attempt number `attempts` to clean a device after a session failed. Another one follows.
    case cleanupFailed(String, attempts: Int)
    /// The device is clean after all.
    case cleanupRecovered(String)
    /// The Mac makes no more attempts: a person has to look at the device.
    case cleanupAbandoned(String)
}

extension DeviceSessions {
    /// How long a real device has to be out of reach before its holder is told that it is gone:
    /// Wi-Fi drops for a moment.
    static let lossConfirmation: TimeInterval = 5

    /// Every report from now on, after the devices that already wait for a person.
    public func deviceReports() -> AsyncStream<DeviceReport> {
        let (stream, continuation) = AsyncStream<DeviceReport>.makeStream(bufferingPolicy: .bufferingNewest(256))
        let id = UUID()
        for device in failedShutdowns.sorted() { continuation.yield(.cleanupAbandoned(device)) }
        reportObservers[id] = continuation
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeReportObserver(id) }
        }
        return stream
    }

    private func removeReportObserver(_ id: UUID) {
        reportObservers[id] = nil
    }

    private func send(_ report: DeviceReport) {
        for observer in reportObservers.values { observer.yield(report) }
    }

    /// Takes what the registry says happened. `listed`: whether the registry still has the device.
    func take(_ news: DeviceNews, listed: (String) -> Bool) {
        switch news {
        case .tier(let id, let tier): send(.tier(id, tier))
        case .tierRefused(let id, let tier): send(.tierRefused(id, tier))
        case .stopped(let stop):
            let id = stop.id.rawValue
            if case .asked = stop.cause { return send(.stopped(stop, during: nil)) }
            guard let hold = holds[id], !hold.deviceStopped else { return send(.stopped(stop, during: nil)) }
            guard stop.cause == .disconnected, listed(id) else { return lose(stop) }
            holds[id]?.missing = stop
            let deadline = clock.now.addingTimeInterval(Self.lossConfirmation)
            Task { [weak self, clock] in
                try? await clock.sleep(until: deadline)
                await self?.confirmLoss(stop, during: hold.sessionID)
            }
        }
    }

    private func confirmLoss(_ stop: DeviceStop, during session: UUID) {
        let id = stop.id.rawValue
        guard let hold = holds[id], hold.sessionID == session, hold.missing == stop else { return }
        if devices[id]?.isRunning == true {
            holds[id]?.missing = nil
        } else {
            lose(stop)
        }
    }

    /// The device of a session stopped by itself. A fleet agent's hold stays until the agent has
    /// read that, or lets go: every request until then is answered with it, and none reaches a
    /// device that was started again meanwhile.
    func lose(_ stop: DeviceStop) {
        let id = stop.id.rawValue
        guard let hold = holds[id] else { return }
        holds[id]?.missing = nil
        if hold.leased { holds[id]?.deviceStopped = true }
        send(.stopped(stop, during: hold.sessionID))
    }

    /// The devices of fleet agents' holds that stopped by themselves. The hub is still shown them
    /// after they left the list, because it ends the hold of a device that is not there.
    public func stoppedDevices() -> Set<String> {
        Set(holds.filter { $0.value.deviceStopped }.keys)
    }

    /// The answer to every request of `agent` for a held device that stopped by itself. Asking
    /// keeps the hold, as any call does, so the agent reads this and not that its hold expired.
    func stoppedRefusal(_ deviceID: String, agent: SessionHolder) -> SessionRefusal? {
        guard let hold = holds[deviceID], hold.deviceStopped, hold.holder == agent else { return nil }
        holds[deviceID]?.agentDeadline = clock.now.addingTimeInterval(grace)
        schedule()
        return .deviceStopped
    }

    // MARK: Cleanups

    func cleanupFailed(_ deviceID: String, attempts: Int) {
        failingCleanups.insert(deviceID)
        send(.cleanupFailed(deviceID, attempts: attempts))
    }

    /// Reports the cleanups that are done and the devices that now wait for a person. Called after
    /// every change of either.
    func reportCleanups() {
        for id in failingCleanups where drains[id] == nil && failedCleanups[id] == nil && lateWork[id] == nil {
            failingCleanups.remove(id)
            send(.cleanupRecovered(id))
        }
        for id in failedShutdowns.subtracting(abandonedCleanups).sorted() {
            abandonedCleanups.insert(id)
            send(.cleanupAbandoned(id))
        }
    }
}
