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
    /// An event with several numbers, each by name.
    typealias Measured = @Sendable (_ event: String, _ device: String, _ reason: String, _ counts: [String: UInt32]) -> Void

    private let singleUse: Bool
    private let isRunning: @Sendable (String) async -> Bool
    private let wait: @Sendable (Duration) async -> Void
    private let report: Report
    private let measured: Measured
    /// How often each thing happened in the window that began when it was told.
    private let state = Mutex(State())

    private struct State {
        /// What happens again and again, by what it is, while `loopWindow` lasts.
        var loops: [String: Loop] = [:]
        /// The stops that wait to be told from restarts, oldest first. Whoever takes one out
        /// tells it.
        var waiting: [(id: UUID, tell: @Sendable (_ restarted: Bool) -> Void)] = []
        /// Whether the Mac quits: nothing waits any more.
        var leaving = false
    }

    private struct Loop {
        var count: UInt32 = 1
        let tell: @Sendable (UInt32?) -> Void
    }

    /// - Parameter singleUse: a disposable worker, whose one device is made, stopped and deleted
    ///   with events of their own. Only the loss of a held device is left to tell.
    init(
        singleUse: Bool, isRunning: @escaping @Sendable (String) async -> Bool,
        wait: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
        measured: @escaping Measured,
        report: @escaping Report
    ) {
        self.singleUse = singleUse
        self.isRunning = isRunning
        self.wait = wait
        self.measured = measured
        self.report = report
    }

    /// Starts the reports for `link`. The task ends with the sessions' reports, or when it is
    /// cancelled.
    static func start(
        _ link: HubLink, sessions: DeviceSessions
    ) -> (reports: HubLinkDeviceReports, task: Task<Void, Never>) {
        let reports = HubLinkDeviceReports(
            singleUse: sessions.fleetSingleUse, isRunning: { [weak sessions] in await sessions?.isRunning($0) == true },
            measured: { [weak link] event, device, reason, counts in
                link?.report(event: event, device: device, reason: reason, counts: counts)
            }
        ) { [weak link] event, device, reason, count in
            link?.report(event: event, device: device, reason: reason, count: count)
        }
        return (reports, Task {
            for await report in await sessions.deviceReports() { reports.take(report) }
        })
    }

    /// The Mac quits: what waits is told now, as it looks now, and what follows at once.
    func leave() {
        let (waiting, loops) = state.withLock { state in
            state.leaving = true
            defer {
                state.waiting = []
                state.loops = [:]
            }
            return (state.waiting, state.loops)
        }
        for item in waiting { item.tell(false) }
        for (_, loop) in loops.sorted(by: { $0.key < $1.key }) where loop.count > 1 { loop.tell(loop.count) }
    }

    func take(_ item: DeviceReport) {
        switch item {
        case .stopped(let stop, let session): stopped(stop, during: session)
        // The core puts the reason to the removal it finds in the Mac's list.
        case .deleted(let id, let reason): if !singleUse { report("removed", id.rawValue, reason.rawValue, nil) }
        case .tier(let id, let tier, let cost):
            // The groups of services that are off, and the seconds the start took, where known.
            var counts: [String: UInt32] = [:]
            if let off = cost.groupsOff { counts["off"] = UInt32(clamping: off) }
            if let seconds = cost.seconds { counts["seconds"] = UInt32(clamping: seconds) }
            measured("tier", id.rawValue, tier.rawValue, counts)
        case .tierRefused(let id, let tier): report("tier", id.rawValue, tier.rawValue + "-refused", nil)
        // A disposable worker is thrown away after its hold, clean or not.
        case .cleanupFailed(let id, let attempts):
            if !singleUse { report("cleanup_retried", id, nil, UInt32(clamping: attempts)) }
        case .cleanupRecovered(let id):
            if !singleUse { report("cleanup_recovered", id, nil, nil) }
        case .cleanupAbandoned(let id):
            if !singleUse { report("cleanup_abandoned", id, nil, nil) }
        case .cleanupStalled(let id, let stage):
            if !singleUse { report("cleanup_stalled", id, stage.rawValue, nil) }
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
                unlessRestarted(id) { [report] restarted in
                    report("stopped", id, restarted ? "restart" : "outside", count)
                }
            }
        }
    }

    /// Each stop somebody asked for is one event. A device that runs again at once was restarted,
    /// unless a rule or the end of a hold stopped it: then the start is another matter.
    private func asked(_ id: String, _ reason: DeviceStopReason) {
        switch reason {
        case .hold, .idleShutdown, .idleDelete, .freeDisk, .shutdownAll:
            return report("stopped", id, reason.rawValue, nil)
        case .person, .tool, .startFailed: break
        }
        unlessRestarted(id) { [report] restarted in
            report("stopped", id, restarted ? "restart" : reason.rawValue, nil)
        }
    }

    /// Tells of a stop once it is clear whether the device runs again.
    private func unlessRestarted(_ device: String, tell: @escaping @Sendable (_ restarted: Bool) -> Void) {
        let id = UUID()
        let leaving = state.withLock { state -> Bool in
            if !state.leaving { state.waiting.append((id, tell)) }
            return state.leaving
        }
        guard !leaving else { return tell(false) }
        Task { [self] in
            await wait(Self.restartWait)
            let runs = await isRunning(device)
            let mine = state.withLock { state in
                state.waiting.firstIndex { $0.id == id }.map { state.waiting.remove(at: $0).tell }
            }
            mine?(runs)
        }
    }

    /// Tells the first time something happens, and once more after `loopWindow`, with how often it
    /// happened, when that was more than once.
    private func repeated(_ key: String, tell: @escaping @Sendable (UInt32?) -> Void) {
        let first = state.withLock { state -> Bool in
            // Nobody waits for the rest of a loop any more.
            if state.leaving { return true }
            state.loops[key]?.count += 1
            guard state.loops[key] == nil else { return false }
            state.loops[key] = Loop(tell: tell)
            return true
        }
        guard first else { return }
        tell(nil)
        Task { [self] in
            await wait(Self.loopWindow)
            let count = state.withLock { $0.loops.removeValue(forKey: key)?.count } ?? 1
            if count > 1 { tell(count) }
        }
    }
}
