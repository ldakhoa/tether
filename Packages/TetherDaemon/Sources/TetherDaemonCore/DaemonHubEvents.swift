import Foundation
import Synchronization
import TetherHubLink

/// Passes the daemon's events that a fleet hub keeps in its history on to the hub this Mac has
/// joined: a typed name, a device ID and a short code, never a message, path or name. Events from
/// before the link exists (a disposable worker creates and boots its device first) wait, at most
/// `pendingLimit` of them, and go to the link in order once it is attached.
final class DaemonHubEvents: Sendable {
    typealias Report = (event: String, device: String?, reason: String?, count: UInt32?, at: Int64?, baseline: String?)

    private struct State {
        var link: HubLink?
        var pending: [Report] = []
    }

    private let state = Mutex(State())

    /// The most events kept before a link is attached; the oldest go first.
    static let pendingLimit = 32

    /// How long a stopping Mac waits for its last events to reach the hub.
    static let flushWait: Duration = .seconds(3)

    /// The hub's event for each daemon event it takes. Memory pressure and low disk are reported
    /// by the link itself, for every Mac that joins a fleet.
    static let forwarded: [String: String] = [
        "provisioned": "provisioned",
        "warmed": "warmed",
        "replenishing": "replenishing",
        "retired": "retired",
        "cleanup_unconfirmed": "cleanup_unconfirmed",
        "worker_crashed": "crashed",
        "simulator_service_problem": "simulator_problem",
        "simulator_service_restarted": "simulator_service_restarted",
        "simulator_service_recovered": "simulator_recovered",
        "boot_stalled": "boot_stalled",
        "creation_stalled": "creation_stalled",
        "cleanup_stalled": "cleanup_stalled",
        "driver_started": "driver_started",
        "idle_cpu": "idle_cpu",
        "settle_started": "settle_started",
        "settle_ended": "settle_ended",
    ]

    /// Sends the events kept so far to `link`, then every later one.
    func attach(_ link: HubLink) {
        let pending = state.withLock { state -> [Report] in
            state.link = link
            defer { state.pending = [] }
            return state.pending
        }
        for report in pending {
            Self.send(report, to: link)
        }
    }

    private static func send(_ report: Report, to link: HubLink) {
        link.report(
            event: report.event, device: report.device, reason: report.reason, count: report.count, at: report.at,
            baseline: report.baseline
        )
    }

    /// Set by the supervisor of disposable workers: what happened to this worker's slot while no
    /// worker had a link to the hub, as `event:seconds:device:reason` separated by commas.
    static let pastVariable = "TETHER_FLEET_WORKER_PAST"
    /// The most of them a worker takes over, and which.
    static let pastLimit = 8
    static let pastEvents: Set<String> = ["recovered", "recovery_failed", "purged", "purge_failed", "boot_stalled"]

    /// Reads `text` as the supervisor writes it. An entry that is anything else is left out.
    static func past(_ text: String, now: Date = .now) -> [Report] {
        text.split(separator: ",").prefix(pastLimit).compactMap { entry in
            let parts = entry.split(separator: ":", omittingEmptySubsequences: false).map(String.init)
            guard parts.count == 4, pastEvents.contains(parts[0]),
                  let at = Int64(parts[1]), at > 0, at <= Int64(now.timeIntervalSince1970),
                  isWord(parts[2], limit: 128), isWord(parts[3], limit: 32) else { return nil }
            return (parts[0], parts[2].isEmpty ? nil : parts[2], parts[3].isEmpty ? nil : parts[3], nil, at, nil)
        }
    }

    private static func isWord(_ text: String, limit: Int) -> Bool {
        text.utf8.count <= limit && text.utf8.allSatisfy {
            (0x30...0x39).contains($0) || (0x41...0x5A).contains($0) || (0x61...0x7A).contains($0) || $0 == 0x2D || $0 == 0x5F
        }
    }

    /// Queues what the supervisor handed over, before anything of this worker's own.
    func takePast() {
        guard let value = getenv(Self.pastVariable).map({ String(cString: $0) }) else { return }
        // Nothing this process starts is told.
        unsetenv(Self.pastVariable)
        let reports = Self.past(value)
        state.withLock { $0.pending.insert(contentsOf: reports, at: 0) }
    }

    /// The events waiting for a link.
    var pending: [Report] { state.withLock { $0.pending } }

    /// The hub event for daemon event `event` with `fields`, if the hub takes it.
    static func translate(_ event: String, fields: [String: String]) -> Report? {
        guard let forwarded = forwarded[event] else { return nil }
        switch event {
        case "boot_stalled", "creation_stalled", "cleanup_stalled":
            return (forwarded, fields["device"], fields["stage"], nil, nil, nil)
        case "driver_started": return (forwarded, fields["device"], fields["backend"], nil, nil, nil)
        case "idle_cpu": return (forwarded, fields["device"], fields["tier"], fields["cpu"].flatMap { UInt32($0) }, nil, nil)
        default: break
        }
        if event.hasPrefix("settle_") {
            // Told for a device made from a baseline, by the baseline's name and version.
            guard let baseline = fields["baseline"] else { return nil }
            // The start has no outcome: its reason stays the baseline, where older hubs read it.
            let reason = event == "settle_started" ? baseline : fields["outcome"]
            return (forwarded, fields["device"], reason, fields["seconds"].flatMap { UInt32($0) }, nil, baseline)
        }
        let count = fields["boot_ms"].flatMap { UInt32($0) }
        // A simulator problem's code, such as `simulator_service_not_answering`, without the part
        // every one of them shares: a hub keeps codes of at most 32 characters.
        let reason = fields["problem"].map { $0.replacing("simulator_", with: "", maxReplacements: 1) }
        return (forwarded, fields["device"], reason, count, nil, nil)
    }

    func forward(_ event: String, fields: [String: String]) {
        guard var report = Self.translate(event, fields: fields) else { return }
        let link = state.withLock { state -> HubLink? in
            guard state.link == nil else { return state.link }
            // It may wait for minutes, so it keeps the time it happened.
            report.at = Int64(Date.now.timeIntervalSince1970)
            state.pending.append(report)
            if state.pending.count > Self.pendingLimit { state.pending.removeFirst() }
            return nil
        }
        if let link { Self.send(report, to: link) }
    }
}
