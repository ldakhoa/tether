import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost

/// What a Mac that keeps device sessions tells its hub about its devices, beside their list: one
/// that stopped and why, a simulator that runs with another service tier, and a cleanup that did
/// not succeed at once (see the event table in docs/fleet-hub.md). The core adds the devices that
/// come and go, and limits the reports about cleanups.
///
/// Nothing here looks at a device: the reports come from the device lists the Mac keeps anyway.
final class HubLinkDeviceReports: Sendable {
    /// How long a device that stopped may take to run again and count as restarted.
    static let restartWait: Duration = .seconds(3)
    /// How long a device that keeps stopping is one event.
    static let loopWindow: Duration = .seconds(600)

    typealias Report = @Sendable (_ event: String, _ device: String, _ reason: String?, _ count: UInt32?) -> Void

    private let singleUse: Bool
    private let isRunning: @Sendable (String) async -> Bool
    private let wait: @Sendable (Duration) async -> Void
    private let report: Report
    /// How often each thing happened in the window that began when it was told.
    private let times = Mutex<[String: UInt32]>([:])

    /// - Parameter singleUse: a disposable worker, whose one device is made, stopped and deleted
    ///   with events of their own. Only the loss of a held device is left to tell.
    init(
        singleUse: Bool, isRunning: @escaping @Sendable (String) async -> Bool,
        wait: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
        report: @escaping Report
    ) {
        self.singleUse = singleUse
        self.isRunning = isRunning
        self.wait = wait
        self.report = report
    }

    /// Starts the reports for `link`; cancel the tasks to stop them.
    static func start(_ link: HubLink, sessions: DeviceSessions) -> [Task<Void, Never>] {
        let reports = HubLinkDeviceReports(
            singleUse: sessions.fleetSingleUse, isRunning: { [weak sessions] in await sessions?.isRunning($0) == true }
        ) { [weak link] event, device, reason, count in
            link?.report(event: event, device: device, reason: reason, count: count)
        }
        return [Task {
            for await report in await sessions.deviceReports() { reports.take(report) }
        }]
    }

    func take(_ item: DeviceReport) {
        switch item {
        case .stopped(let stop, let session): stopped(stop, during: session)
        case .tier(let id, let tier): report("tier", id.rawValue, tier.rawValue, nil)
        case .tierRefused(let id, let tier): report("tier", id.rawValue, tier.rawValue + "-refused", nil)
        // A disposable worker is thrown away after its hold, clean or not.
        case .cleanupFailed(let id, let attempts):
            if !singleUse { report("cleanup_retried", id, nil, UInt32(clamping: attempts)) }
        case .cleanupRecovered(let id):
            if !singleUse { report("cleanup_recovered", id, nil, nil) }
        case .cleanupAbandoned(let id):
            if !singleUse { report("cleanup_abandoned", id, nil, nil) }
        }
    }

    private func stopped(_ stop: DeviceStop, during session: UUID?) {
        let id = stop.id.rawValue
        if case .asked(let reason) = stop.cause {
            if !singleUse { asked(id, reason) }
            return
        }
        // The service's own event says what happened, for all its simulators at once.
        if stop.cause == .serviceEnded {
            if session != nil || !singleUse { report("stopped", id, "simulator_service", nil) }
            return
        }
        if let session {
            let reason = switch stop.cause {
            case .outside: "outside"
            case .disconnected: "disconnected"
            default: "process_ended"
            }
            // The holder's alert waits for this, so it goes out before anything else.
            repeated("\(id) \(session)") { [report] count in report("lost", id, reason, count) }
        } else if !singleUse, stop.cause != .disconnected {
            // A phone nobody uses that went out of reach is seen in the device list.
            repeated(id) { [self] count in
                await wait(Self.restartWait)
                let runs = await isRunning(id)
                report("stopped", id, runs ? "restart" : "outside", count)
            }
        }
    }

    /// Each stop somebody asked for is one event. A device that runs again at once was restarted.
    private func asked(_ id: String, _ reason: DeviceStopReason) {
        guard reason != .hold else { return report("stopped", id, reason.rawValue, nil) }
        Task { [self] in
            await wait(Self.restartWait)
            let runs = await isRunning(id)
            report("stopped", id, runs ? "restart" : reason.rawValue, nil)
        }
    }

    /// Tells the first time something happens, and once more after `loopWindow`, with how often it
    /// happened, when that was more than once.
    private func repeated(_ key: String, tell: @escaping @Sendable (UInt32?) async -> Void) {
        let first = times.withLock { times -> Bool in
            times[key, default: 0] += 1
            return times[key] == 1
        }
        guard first else { return }
        Task { [self] in
            await tell(nil)
            await wait(Self.loopWindow)
            let count = times.withLock { $0.removeValue(forKey: key) } ?? 1
            if count > 1 { await tell(count) }
        }
    }
}
