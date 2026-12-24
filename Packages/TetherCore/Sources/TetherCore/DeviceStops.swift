import Foundation
import Synchronization

/// Who asked Tether to stop or delete a device, or which of the Mac's own rules did it. Set
/// `current` around a call that does either for another reason than a person's choice.
public enum DeviceStopReason: String, Sendable {
    /// A person, in the app or in the browser page.
    case person
    /// An agent's tool call.
    case tool
    /// Tether, after the hold or session that started the device.
    case hold
    /// Tether, because the device did not start in the time set for it.
    case startFailed = "start_failed"
    /// Nobody used it for as long as `--idle-shutdown` says.
    case idleShutdown = "idle_shutdown"
    /// Nobody used it for as long as `--idle-delete` says.
    case idleDelete = "idle_delete"
    /// The disk had less room than `--free-disk` keeps.
    case freeDisk = "free_disk"
    /// `tether shutdown --all`.
    case shutdownAll = "shutdown_all"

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
    /// Tether deleted it.
    case deleted(DeviceID, DeviceStopReason)
    /// A simulator runs with another service tier than before.
    case tier(DeviceID, SimulatorServiceTier.Name, cost: TierCost = TierCost())
    /// A simulator did not take the service tier its start asked for.
    case tierRefused(DeviceID, SimulatorServiceTier.Name)
}

/// What a change of service tier came to. A part that is not known is nil.
public struct TierCost: Sendable, Equatable {
    /// How many groups of services are off now.
    public var groupsOff: Int?
    /// The seconds from the start Tether made until the simulator was seen with the tier.
    public var seconds: Int?

    public init(groupsOff: Int? = nil, seconds: Int? = nil) {
        self.groupsOff = groupsOff
        self.seconds = seconds
    }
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

    /// How many deletions are kept for a registry that lists its devices later.
    static let deletionLimit = 64

    private struct Deletions {
        /// Only grows.
        var number: UInt64 = 0
        var latest: [(number: UInt64, id: DeviceID, reason: DeviceStopReason)] = []
    }

    private let deletionLog = Mutex(Deletions())
    private let asks = Mutex<[String: [UUID: Ask]]>([:])
    /// The last start of each device that is over.
    private let lastStarts = Mutex<[String: (begun: ContinuousClock.Instant, ended: ContinuousClock.Instant)]>([:])

    public init() {}

    enum Asked: Equatable {
        case start
        case stop(DeviceStopReason)
    }

    /// Tether deleted `id`. Every registry over the same devices tells it with its next list.
    func deleted(_ id: DeviceID, _ reason: DeviceStopReason) {
        deletionLog.withLock { deletions in
            deletions.number += 1
            deletions.latest.append((deletions.number, id, reason))
            if deletions.latest.count > Self.deletionLimit { deletions.latest.removeFirst() }
        }
    }

    /// The deletions after number `number`, oldest first, and the number of the last one.
    func deletions(after number: UInt64) -> (news: [DeviceNews], number: UInt64) {
        deletionLog.withLock { deletions in
            (deletions.latest.filter { $0.number > number }.map { .deleted($0.id, $0.reason) }, deletions.number)
        }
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
            if let ask = asks[key]?[id], ask.reason == nil { lastStarts.withLock { $0[key] = (ask.begun, now) } }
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

    /// When Tether's start of the device began: the one under way, or one that ended so lately
    /// that its outcome may still arrive.
    func startBegan(_ key: String) -> ContinuousClock.Instant? {
        let underWay = asks.withLock { asks in
            (asks[key] ?? [:]).values.filter { $0.reason == nil && $0.ended == nil }.map(\.begun).max()
        }
        if let underWay { return underWay }
        return lastStarts.withLock { starts in
            starts[key].flatMap { ContinuousClock.now - $0.ended < Self.settle ? $0.begun : nil }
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
        guard !first, previous != tier else { return nil }
        // A simulator started with `--slim` alone does not say which groups it kept.
        var cost = TierCost(groupsOff: tier == .stock ? 0 : device.serviceTier?.switchedOff.count)
        if let began = stops.startBegan(key) { cost.seconds = Int((ContinuousClock.now - began).components.seconds) }
        return .tier(device.id, tier, cost: cost)
    }
}
