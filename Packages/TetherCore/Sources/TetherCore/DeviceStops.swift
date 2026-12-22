import Foundation
import Synchronization

/// Who asked Tether to stop a device. Set `current` around a call that stops one for another
/// reason than a person's choice.
public enum DeviceStopReason: String, Sendable {
    /// A person, in the app or in the browser page.
    case person
    /// An agent's tool call.
    case tool
    /// Tether, after the hold or session that started the device.
    case hold
    /// Tether, because the device did not start in the time set for it.
    case startFailed = "start_failed"

    @TaskLocal public static var current: DeviceStopReason = .person
}

/// A running device that no longer runs.
public struct DeviceStop: Sendable, Equatable {
    public enum Cause: Sendable, Equatable {
        /// Tether was asked to stop it.
        case asked(DeviceStopReason)
        /// It was shut down in order, by something other than Tether.
        case outside
        /// It stopped without being shut down.
        case processEnded
        /// A real device can no longer be reached.
        case disconnected
        /// The service that runs every simulator ended, and this simulator with it.
        case serviceEnded
    }

    public let id: DeviceID
    public let cause: Cause

    public init(id: DeviceID, cause: Cause) {
        self.id = id
        self.cause = cause
    }
}

/// What happened to a device that its state alone does not say.
public enum DeviceNews: Sendable, Equatable {
    case stopped(DeviceStop)
    /// A simulator runs with another service tier than before.
    case tier(DeviceID, SimulatorServiceTier.Name)
    /// A simulator did not take the service tier its start asked for.
    case tierRefused(DeviceID, SimulatorServiceTier.Name)
}

/// The starts and stops Tether makes itself, so that a device that stops by itself can be told
/// from one that was asked to. Every `DeviceRegistry` of a program over the same devices takes the
/// same object: one registry may stop what another one lists.
public final class DeviceStops: Sendable {
    /// How long after an operation its outcome may still arrive in a device list. Emulators are
    /// listed every two seconds.
    static let settle: Duration = .seconds(10)

    private struct Ask {
        /// Nil for a start, during which a device may go down and up again.
        let reason: DeviceStopReason?
        let begun: ContinuousClock.Instant
        var ended: ContinuousClock.Instant?
    }

    private let asks = Mutex<[String: [UUID: Ask]]>([:])

    public init() {}

    enum Asked: Equatable {
        case start
        case stop(DeviceStopReason)
    }

    func begin(_ key: String, _ reason: DeviceStopReason?) -> UUID {
        let id = UUID()
        asks.withLock { $0[key, default: [:]][id] = Ask(reason: reason, begun: .now) }
        return id
    }

    /// `settles`: the device may still be listed as it was before the operation.
    func end(_ key: String, _ id: UUID, settles: Bool) {
        asks.withLock { asks in
            let now = ContinuousClock.now
            if settles { asks[key]?[id]?.ended = now } else { asks[key]?[id] = nil }
            for (key, entries) in asks {
                let kept = entries.filter { $0.value.ended.map { now - $0 < Self.settle } ?? true }
                asks[key] = kept.isEmpty ? nil : kept
            }
        }
    }

    /// What Tether did that explains why a device stopped that has run `since` then: a stop it
    /// asked for comes before a start under way. A run that began after the operation ended is
    /// another one.
    func explanation(for key: String, runningSince since: ContinuousClock.Instant) -> Asked? {
        asks.withLock { asks in
            let now = ContinuousClock.now
            let entries = (asks[key] ?? [:]).values.filter { ask in
                ask.ended.map { now - $0 < Self.settle && since < $0 } ?? true
            }
            if let stop = entries.filter({ $0.reason != nil }).max(by: { $0.begun < $1.begun }), let reason = stop.reason {
                return .stop(reason)
            }
            return entries.isEmpty ? nil : .start
        }
    }

    /// Whether Tether starts the device now.
    func isStarting(_ key: String) -> Bool {
        asks.withLock { ($0[key] ?? [:]).values.contains { $0.reason == nil && $0.ended == nil } }
    }
}

/// Finds in a backend's lists the devices that stopped and the simulators that run with another
/// service tier. `DeviceRegistry` calls it with every list it applies.
struct DeviceRuns {
    private struct Run {
        let device: DeviceDescriptor
        var since: ContinuousClock.Instant
        var date: Date
        /// It was seen shutting down.
        var orderly = false
        /// It was seen starting again, which is no stop: an emulator restarts its guest.
        var restarting = false
    }

    private var runs: [String: Run] = [:]
    /// Tiers by device. One that is not here had none, which is `stock`.
    private var tiers: [String: SimulatorServiceTier.Name] = [:]

    /// - Parameters:
    ///   - devices: the backend's whole list, without the devices this Mac does not offer.
    ///   - first: the backend was not listed before, so nothing in it is a change.
    ///   - unanswered: the backend lists nothing at all.
    ///   - serviceEnded: whether the service a device ran in ended after the date.
    mutating func follow(
        _ devices: [DeviceDescriptor], from backendID: String, first: Bool, unanswered: Bool, stops: DeviceStops,
        serviceEnded: (DeviceDescriptor, Date) -> Bool
    ) -> [DeviceNews] {
        var news: [DeviceNews] = []
        var listed: Set<String> = []
        for device in devices {
            let key = device.id.rawValue.lowercased()
            listed.insert(key)
            switch device.state {
            case .booted:
                if runs[key]?.device.backendID != backendID || runs[key]?.restarting == true {
                    runs[key] = Run(device: device, since: .now, date: .now)
                } else {
                    runs[key]?.orderly = false
                }
                if let tier = tierNews(device, key, first: first, stops: stops) { news.append(tier) }
            case .booting:
                runs[key]?.restarting = true
            case .shuttingDown:
                runs[key]?.orderly = true
            case .shutdown, .unavailable:
                guard runs[key]?.device.backendID == backendID else { continue }
                if let stop = stopped(key, stops: stops, serviceEnded: serviceEnded) { news.append(.stopped(stop)) }
            }
        }
        for (key, run) in runs where run.device.backendID == backendID && !listed.contains(key) {
            // A simulator or emulator system that lists nothing did not answer. A deleted device
            // is the exception: Tether was asked for that.
            if unanswered, run.device.kind != .physical, stops.explanation(for: key, runningSince: run.since) == nil { continue }
            if let stop = stopped(key, stops: stops, serviceEnded: serviceEnded) { news.append(.stopped(stop)) }
        }
        return news
    }

    private mutating func stopped(
        _ key: String, stops: DeviceStops, serviceEnded: (DeviceDescriptor, Date) -> Bool
    ) -> DeviceStop? {
        guard let run = runs.removeValue(forKey: key) else { return nil }
        let cause: DeviceStop.Cause
        switch stops.explanation(for: key, runningSince: run.since) {
        case .start?: return nil
        case .stop(let reason)?: cause = .asked(reason)
        case nil where run.device.kind == .physical: cause = .disconnected
        case nil where serviceEnded(run.device, run.date): cause = .serviceEnded
        case nil: cause = run.orderly ? .outside : .processEnded
        }
        return DeviceStop(id: run.device.id, cause: cause)
    }

    private mutating func tierNews(_ device: DeviceDescriptor, _ key: String, first: Bool, stops: DeviceStops) -> DeviceNews? {
        guard device.kind == .simulator else { return nil }
        let tier = device.isSlim ? device.serviceTier?.name ?? .slim : .stock
        // A simulator is listed as running before its tier is confirmed, and as `stock` until then.
        if tier == .stock, !first, stops.isStarting(key) { return nil }
        let previous = tiers.updateValue(tier, forKey: key) ?? .stock
        return first || previous == tier ? nil : DeviceNews.tier(device.id, tier)
    }
}
