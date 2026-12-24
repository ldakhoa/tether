import Foundation
import TetherCore

/// What a fleet hub is told about the devices of a Mac, beside their list.
public enum DeviceReport: Sendable, Equatable {
    /// A device stopped. `during` is the session that held it when it stopped by itself; it is
    /// nil for a device nobody held, and for a stop Tether was asked for.
    case stopped(DeviceStop, during: UUID?)
    /// Tether deleted a device, for the reason given.
    case deleted(DeviceID, DeviceStopReason)
    case tier(DeviceID, SimulatorServiceTier.Name, cost: TierCost = TierCost())
    case tierRefused(DeviceID, SimulatorServiceTier.Name)
    /// Attempt number `attempts` to clean a device after a session failed. Another one follows.
    case cleanupFailed(String, attempts: Int)
    /// The device is clean after all.
    case cleanupRecovered(String)
    /// The Mac makes no more attempts: a person has to look at the device.
    case cleanupAbandoned(String)
    /// A cleanup takes much longer than usual, and still goes on.
    case cleanupStalled(String, CleanupStage)
}

/// What a cleanup is waiting for.
public enum CleanupStage: String, Sendable {
    /// The last calls of the session that ended.
    case calls
    /// What the session left running, such as a recording.
    case cleanup
    /// The device to shut down.
    case shutdown
}

extension DeviceSessions {
    /// How long a real device has to be out of reach before its holder is told that it is gone:
    /// Wi-Fi drops for a moment.
    static let lossConfirmation: TimeInterval = 5

    /// Every report from now on, after the devices that already wait for a person.
    public func deviceReports() -> AsyncStream<DeviceReport> {
        let (stream, continuation) = AsyncStream<DeviceReport>.makeStream(bufferingPolicy: .bufferingNewest(256))
        guard !reportsEnded else {
            continuation.finish()
            return stream
        }
        let id = UUID()
        for device in failedShutdowns.sorted() { continuation.yield(.cleanupAbandoned(device)) }
        reportObservers[id] = continuation
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeReportObserver(id) }
        }
        return stream
    }

    /// Ends every stream of reports after what it holds, once `endAll` is over: nothing comes
    /// after that.
    public func endReports() {
        reportsEnded = true
        for watch in stallWatches.values { watch.cancel() }
        stallWatches = [:]
        for observer in reportObservers.values { observer.finish() }
        reportObservers = [:]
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
        case .tier(let id, let tier, let cost): send(.tier(id, tier, cost: cost))
        case .tierRefused(let id, let tier): send(.tierRefused(id, tier))
        case .deleted(let id, let reason): send(.deleted(id, reason))
        case .stopped(let stop):
            let id = stop.id.rawValue
            if case .asked = stop.cause {
                untoldStops[id] = nil
                return send(.stopped(stop, during: nil))
            }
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

    // MARK: Stops at the end

    /// How long after a stop the registry may still say so. Later it has no reason to.
    private static let stopNews: TimeInterval = 10

    /// The sessions shut the device down now. The registry says so with its next list, unless the
    /// sessions end first (`reportUntoldStops`).
    func stopBegins(_ deviceID: String) {
        let old = clock.now.addingTimeInterval(-Self.stopNews)
        untoldStops = untoldStops.filter { $0.value > old || shutdownsUnderWay.contains($0.key) }
        untoldStops[deviceID] = clock.now
    }

    func stopEnded(_ deviceID: String, stopped: Bool) {
        guard untoldStops[deviceID] != nil else { return }
        guard stopped else { return untoldStops[deviceID] = nil }
        untoldStops[deviceID] = clock.now
        if isEnding { tellStop(deviceID) }
    }

    /// Tells of the stops the registry would have told of, now that it is no longer followed, and
    /// from now on of each stop as it ends.
    func reportUntoldStops() {
        isEnding = true
        let old = clock.now.addingTimeInterval(-Self.stopNews)
        let underWay = shutdownsUnderWay
        for (id, at) in untoldStops.sorted(by: { $0.key < $1.key }) where !underWay.contains(id) {
            if at > old { tellStop(id) } else { untoldStops[id] = nil }
        }
    }

    private func tellStop(_ deviceID: String) {
        untoldStops[deviceID] = nil
        send(.stopped(DeviceStop(id: DeviceID(deviceID), cause: .asked(.hold)), during: nil))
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

    /// Starts a watch for every device that is cleaned now, and ends those of the devices that
    /// are done. Called after every change of either; it does nothing while nobody listens. A
    /// device whose failed cleanup waits for its next attempt was told of already.
    func watchStalls() {
        for (id, watch) in stallWatches where cleanupStage(of: id) == nil {
            watch.cancel()
            stallWatches[id] = nil
        }
        guard !reportObservers.isEmpty else { return }
        let busy = devicesWithUnfinishedCleanup.union(shutdownsUnderWay)
        for id in busy where stallWatches[id] == nil && cleanupStage(of: id) != nil {
            // Told once for each cleanup: the watch stays until the device is done.
            stallWatches[id] = Task { [weak self, stallLimit] in
                do { try await Task.sleep(for: stallLimit) } catch { return }
                await self?.cleanupStalled(id)
            }
        }
    }

    private func cleanupStalled(_ deviceID: String) {
        guard !Task.isCancelled, let stage = cleanupStage(of: deviceID) else { return }
        send(.cleanupStalled(deviceID, stage))
    }

    /// What the cleanup of the device is waiting for, or nil when none is under way.
    private func cleanupStage(of deviceID: String) -> CleanupStage? {
        if let drain = drains[deviceID] { return drain.calls.isEmpty ? .cleanup : .calls }
        if lateWork[deviceID] != nil { return .calls }
        if failedCleanups[deviceID]?.cleanups.contains(where: { $0.attempt != nil }) == true { return .cleanup }
        return isShuttingDown(deviceID) ? .shutdown : nil
    }
}
