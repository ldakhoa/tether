import Foundation
import TetherCore
import TetherRemoteHost

/// How long a device may sit unused before the Mac acts by itself; nil leaves it alone.
public struct IdleLimits: Sendable, Equatable {
    /// How long a virtual device that Tether started may run with nobody using it.
    public var shutdown: TimeInterval?
    /// How long a device that Tether made here may stay shut down.
    public var delete: TimeInterval?

    public init(shutdown: TimeInterval? = nil, delete: TimeInterval? = nil) {
        self.shutdown = shutdown
        self.delete = delete
    }

    public var isOff: Bool { shutdown == nil && delete == nil }
}

/// Shuts down the virtual devices Tether started and nobody uses, and deletes the ones Tether made
/// and nobody has used for long (`--idle-shutdown`, `--idle-delete`).
///
/// Both are off unless the Mac's owner sets them. A device is deleted only when Tether's own record
/// says it made it, the record still matches, and nobody holds, waits for, shows, records or starts
/// it. Whatever cannot be told counts as in use, so the device stays. While the Mac has less free
/// disk space than it keeps, those devices go before their time, longest unused first, though never
/// within `unusedBeforeMakingRoom` of their last use.
public actor IdleDevices {
    public enum Report: Sendable, Equatable {
        case shutDown(DeviceID)
        case deleted(DeviceID)
        /// Said once for each device and reason.
        case kept(DeviceID, DeviceKept)
    }

    /// Three readings of one moment. The first never jumps and counts while the Mac sleeps, the
    /// second stands still while it does, and the third is what a restart can still compare.
    public struct Moment: Sendable {
        public var uptime: ContinuousClock.Instant
        public var awake: SuspendingClock.Instant
        public var date: Date

        public init(
            uptime: ContinuousClock.Instant = .now, awake: SuspendingClock.Instant = .now, date: Date = Date()
        ) {
            self.uptime = uptime
            self.awake = awake
            self.date = date
        }
    }

    /// How long Tether watches a device before it deletes it, whatever its record says: a date
    /// that jumped, or a Mac that was just started or woken for this very device, must not cost it.
    public static let watchBeforeDeleting: Duration = .seconds(600)
    /// How long a device stays when only a full disk asks for it. Whoever holds a device can fill the
    /// disk, so that alone must not cost somebody else the device they just put down. The owner's
    /// limit needs no comparison here: a device past a shorter one goes for that reason.
    public static let unusedBeforeMakingRoom: TimeInterval = 3600
    /// How long a device is left alone after an attempt that did not work.
    static let pause: Duration = .seconds(600)

    private let registry: DeviceRegistry
    private let limits: IdleLimits
    private let sessions: DeviceSessions?
    /// Whether the Mac belongs to a hub, where somebody may wait for a device of this Mac.
    private let joined: Bool
    private let isTemporary: @Sendable (String) -> Bool
    private let isInUse: @Sendable (DeviceID) async -> Bool
    private let lastUse: @Sendable (DeviceID) -> ContinuousClock.Instant?
    private let now: @Sendable () -> Moment
    private let report: @Sendable (Report) -> Void

    /// Since when each registration sits unused in the state it is in, and since when Tether, on a
    /// Mac that is awake, has watched it do so.
    private var unused: [UUID: (running: Bool, since: ContinuousClock.Instant, watched: SuspendingClock.Instant)] = [:]
    private var paused: [UUID: ContinuousClock.Instant] = [:]
    private var told: [DeviceID: Set<DeviceKept>] = [:]

    public init(
        registry: DeviceRegistry, limits: IdleLimits, sessions: DeviceSessions?, joined: Bool,
        isTemporary: @escaping @Sendable (String) -> Bool = { _ in false },
        isInUse: @escaping @Sendable (DeviceID) async -> Bool,
        lastUse: @escaping @Sendable (DeviceID) -> ContinuousClock.Instant? = { _ in nil },
        now: @escaping @Sendable () -> Moment = { Moment() },
        report: @escaping @Sendable (Report) -> Void
    ) {
        self.registry = registry
        self.limits = limits
        self.sessions = sessions
        self.joined = joined
        self.isTemporary = isTemporary
        self.isInUse = isInUse
        self.lastUse = lastUse
        self.now = now
        self.report = report
    }

    /// Looks at the devices until the task is cancelled.
    public func run() async {
        guard !limits.isOff else { return }
        let shortest = min(limits.shutdown ?? .infinity, limits.delete ?? .infinity)
        let interval = Duration.seconds(min(60, max(5, shortest / 4)))
        while !Task.isCancelled {
            await check()
            do { try await Task.sleep(for: interval) } catch { return }
        }
    }

    /// Looks at every device once.
    public func check() async {
        let started = Dictionary(
            await registry.devicesStartedHere().map { ($0.device.id, $0.token) }, uniquingKeysWith: { first, _ in first })
        var seen: Set<UUID> = []
        var candidates: [Candidate] = []
        for (device, token, _) in await registry.registeredDevices() {
            guard !Task.isCancelled else { return }
            guard device.kind == .simulator || device.kind == .emulator else { continue }
            seen.insert(token)
            let idle = await idleTime(of: device, token)
            if device.isBooted {
                registry.created?.setIdle(device.id.rawValue, since: nil)
                if let limit = limits.shutdown, let start = started[device.id], let idle, idle >= .seconds(limit), !isPaused(token) {
                    await shutDown(device, token, start: start)
                }
            } else if device.state == .shutdown {
                noteUse(of: device.id)
                if let candidate = await consider(device, token, idle: idle) { candidates.append(candidate) }
            }
        }
        await makeRoom(candidates)
        unused = unused.filter { seen.contains($0.key) }
        paused = paused.filter { seen.contains($0.key) }
    }

    /// How long nobody used the device in the state it is in; nil while somebody does.
    private func idleTime(of device: DeviceDescriptor, _ token: UUID) async -> Duration? {
        let inUse = await isUsed(device.id)
        let moment = self.now(), now = moment.uptime
        guard !inUse, device.isBooted || device.state == .shutdown else {
            unused[token] = nil
            return nil
        }
        var since = now, watched = moment.awake
        if let entry = unused[token], entry.running == device.isBooted { (_, since, watched) = entry }
        if let use = lastUse(device.id), use > since { (since, watched) = (min(use, now), moment.awake) }
        unused[token] = (device.isBooted, since, watched)
        return now - since
    }

    private func isWatchedLongEnough(_ token: UUID) -> Bool {
        guard let watched = unused[token]?.watched else { return false }
        return now().awake - watched >= Self.watchBeforeDeleting
    }

    private func isUsed(_ id: DeviceID) async -> Bool {
        if let sessions, await !sessions.isFree(id.rawValue) { return true }
        return await isInUse(id)
    }

    private func isPaused(_ token: UUID) -> Bool {
        guard let until = paused[token] else { return false }
        return now().uptime < until
    }

    /// Carries a call that came between two looks into the record, whose date the limits go by.
    private func noteUse(of id: DeviceID) {
        guard let use = lastUse(id), let since = registry.created?.device(id.rawValue)?.idleSince else { return }
        let moment = now()
        let date = moment.date.addingTimeInterval(-max(0, (moment.uptime - use) / .seconds(1)))
        // The two clocks drift apart a little, which is no use of the device.
        if date.timeIntervalSince(since) > 1 { registry.created?.setIdle(id.rawValue, since: date) }
    }

    /// Asks again, right before the device goes, whether anybody used it since this look found it
    /// unused. A call that came and went meanwhile leaves only its time behind.
    private func stillUnused(_ id: DeviceID, _ token: UUID) -> @Sendable () async throws -> Void {
        let since = unused[token]?.since
        return { [isInUse, lastUse] in
            guard await !isInUse(id), let since else { throw DeviceKept.inUse }
            if let use = lastUse(id), use > since { throw DeviceKept.inUse }
        }
    }

    private func shutDown(_ device: DeviceDescriptor, _ token: UUID, start: UUID) async {
        let checkUse = stillUnused(device.id, token)
        do {
            try await closed(device.id) { [registry] in
                try await checkUse()
                try await DeviceStopReason.$current.withValue(.idleShutdown) {
                    try await registry.shutdownStartedHere(device.id, requiring: start)
                }
            }
            told[device.id] = nil
            report(.shutDown(device.id))
        } catch {
            keep(device.id, token, error)
        }
    }

    /// A device Tether made that sits unused, though not yet for as long as the limit says.
    private struct Candidate {
        let entry: CreatedDevice
        let token: UUID
        let since: Date
    }

    /// Deletes the device when its time is up. Returns it when only the time is missing.
    private func consider(_ device: DeviceDescriptor, _ token: UUID, idle: Duration?) async -> Candidate? {
        guard let record = registry.created, let entry = record.device(device.id.rawValue) else { return nil }
        let date = now().date
        guard idle != nil else {
            record.setIdle(entry.id, since: nil)
            return nil
        }
        // A date from before the clock was set back says nothing.
        guard let since = entry.idleSince, since <= date else {
            record.setIdle(entry.id, since: date)
            return nil
        }
        guard let limit = limits.delete, isWatchedLongEnough(token), !isPaused(token), !isTemporary(entry.id) else { return nil }
        guard date.timeIntervalSince(since) >= limit else { return Candidate(entry: entry, token: token, since: since) }
        await delete(entry, token, unusedSince: date.addingTimeInterval(-limit), by: .idleDelete)
        return nil
    }

    /// Below the disk space the Mac keeps free (`--free-disk`), the device unused for longest goes
    /// before its time. One each round: the next round reads the disk again. A disk that cannot be
    /// read costs no device.
    private func makeRoom(_ candidates: [Candidate]) async {
        guard !candidates.isEmpty, !Task.isCancelled, case .short = registry.disk?.reading() else { return }
        let cutoff = now().date.addingTimeInterval(-Self.unusedBeforeMakingRoom)
        guard let oldest = candidates.filter({ $0.since <= cutoff }).min(by: { $0.since < $1.since }) else { return }
        await delete(oldest.entry, oldest.token, unusedSince: cutoff, by: .freeDisk)
    }

    private func delete(
        _ entry: CreatedDevice, _ token: UUID, unusedSince cutoff: Date, by rule: DeviceStopReason
    ) async {
        let id = DeviceID(entry.id)
        let checkUse = stillUnused(id, token)
        do {
            try await closed(id) { [registry, sessions, joined] in
                if joined {
                    guard let sessions, await sessions.hubConfirmsUnwanted(entry.id) else { throw DeviceKept.hubUnconfirmed }
                }
                try await checkUse()
                try await DeviceStopReason.$current.withValue(rule) {
                    try await registry.deleteCreated(entry, unusedSince: cutoff, requiring: token)
                }
            }
            told[id] = nil
            report(.deleted(id))
        } catch {
            keep(id, token, error)
        }
    }

    /// Runs `perform` while nobody can take the device. A Mac without sessions cannot close one, so
    /// there only `stillUnused` keeps a device that is used meanwhile.
    private func closed(_ id: DeviceID, perform: @escaping @Sendable () async throws -> Void) async throws {
        if let sessions {
            try await sessions.whileUnused(id.rawValue, perform: perform)
        } else {
            try await perform()
        }
    }

    private func keep(_ id: DeviceID, _ token: UUID, _ error: any Error) {
        guard !(error is CancellationError) else { return }
        paused[token] = now().uptime + Self.pause
        let reason = error as? DeviceKept ?? .failed
        if told[id, default: []].insert(reason).inserted { report(.kept(id, reason)) }
    }
}
