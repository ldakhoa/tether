import Foundation
import Observation
import TetherCore

/// Agent tool calls, newest first. A call appears when it starts and is updated in place when
/// its finished event (same id) arrives. A run of `watch_frame` calls is one entry, listed like a
/// call but leaving the device's "being acted on" state alone: watching sends nothing to it.
@MainActor
@Observable
final class ActivityLog {
    static let defaultCapacity = 300
    /// How long a device counts as "being acted on" after the last event.
    static let recentWindow: TimeInterval = 4

    private(set) var entries: [AgentActivity] = []
    private(set) var lastEventAt: [DeviceID: Date] = [:]
    /// Devices an agent is acting on now or acted on within `recentWindow`.
    private(set) var activeDevices: Set<DeviceID> = []
    let capacity: Int
    @ObservationIgnored private var expiryTasks: [DeviceID: Task<Void, Never>] = [:]

    init(capacity: Int = ActivityLog.defaultCapacity) {
        self.capacity = capacity
    }

    isolated deinit {
        for task in expiryTasks.values { task.cancel() }
    }

    func apply(_ activity: AgentActivity, receivedAt now: Date = .now) {
        if let index = entries.firstIndex(where: { $0.id == activity.id }) {
            entries[index] = activity
        } else {
            entries.insert(activity, at: 0)
            if entries.count > capacity {
                entries.removeLast(entries.count - capacity)
            }
        }
        if let deviceID = activity.deviceID, !activity.isWatchingScreen {
            lastEventAt[deviceID] = now
            updateActive(deviceID, now: now)
        }
    }

    private func updateActive(_ deviceID: DeviceID, now: Date) {
        expiryTasks[deviceID]?.cancel()
        expiryTasks[deviceID] = nil
        guard let current = currentActivity(on: deviceID, now: now) else {
            activeDevices.remove(deviceID)
            return
        }
        activeDevices.insert(deviceID)
        // A running call stays active until its finished event arrives.
        guard current.outcome != .running else { return }
        expiryTasks[deviceID] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.recentWindow))
            guard !Task.isCancelled else { return }
            self?.updateActive(deviceID, now: .now)
        }
    }

    /// Empties the list. Devices stay active until their window passes.
    func clear() {
        entries.removeAll()
    }

    func entries(for deviceID: DeviceID) -> [AgentActivity] {
        entries.filter { $0.deviceID == deviceID }
    }

    /// The call to show on a device's mirror while an agent is acting on it, if any.
    func currentActivity(on deviceID: DeviceID, now: Date = .now) -> AgentActivity? {
        guard let latest = entries.first(where: { $0.deviceID == deviceID && !$0.isWatchingScreen }) else { return nil }
        if latest.outcome == .running { return latest }
        guard let last = lastEventAt[deviceID], now.timeIntervalSince(last) < Self.recentWindow else { return nil }
        return latest
    }
}
