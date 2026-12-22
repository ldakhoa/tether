import Foundation

/// How the Mac reaches the device.
public enum MirrorLink: String, Sendable, Codable, CaseIterable {
    case usb
    case wifi

    public var displayName: String {
        switch self {
        case .usb: "USB"
        case .wifi: "Wi-Fi"
        }
    }
}

/// Where a mirror's picture can come from, best first.
public enum MirrorSourceKind: String, Sendable, Codable, CaseIterable, Comparable {
    /// The CoreDevice display stream, Remote Desktop profile (HEVC 4:4:4).
    case remoteDesktop = "remote-desktop"
    /// The CoreDevice display stream, standard profile (HEVC 4:2:0).
    case standard
    /// macOS's screen capture of a device on USB (AVFoundation).
    case capture
    case screenshots

    public static func < (lhs: Self, rhs: Self) -> Bool {
        allCases.firstIndex(of: lhs)! < allCases.firstIndex(of: rhs)!
    }

    /// Both stream profiles use the device's one media stream server: only one runs at a time.
    var isDeviceStream: Bool { self == .remoteDesktop || self == .standard }

    var profile: DeviceStreamProfile? {
        switch self {
        case .remoteDesktop: .remoteDesktop
        case .standard: .standard
        case .capture, .screenshots: nil
        }
    }
}

public struct MirrorCandidate: Hashable, Sendable, Codable, CustomStringConvertible {
    public var link: MirrorLink
    public var kind: MirrorSourceKind

    public init(_ link: MirrorLink, _ kind: MirrorSourceKind) {
        self.link = link
        self.kind = kind
    }

    public var description: String { "\(kind.rawValue) over \(link.rawValue)" }
}

/// Chooses the mirror's source from what the device and this Mac offer, and moves between
/// sources without a gap: the next source starts while the current one keeps showing, and the
/// current one stops only when the next has shown its first picture. The exception is moving
/// between the two stream profiles, which share the device's stream server: the old stream stops
/// first, and screenshots fill the moment in between. From the standard profile back to the Remote
/// Desktop one the session therefore moves only while the screen is still, when nobody sees it.
///
/// USB comes before Wi-Fi, and within a link the Remote Desktop profile before the standard one,
/// screen capture and screenshots. A source that fails is not tried again until a pause that
/// doubles with each failure in a row (from `firstRetry` up to `longestRetry`); its reason is kept
/// to tell the person why a lesser source is in use. A stream server that is busy with another
/// viewer's stream is no fault of a profile: both wait, for `longestBusyRetry` at most.
struct MirrorSourcePolicy: Sendable {
    struct Availability: Equatable, Sendable {
        /// Links on which the device is reachable now.
        var links: Set<MirrorLink> = []
        /// The device offers the CoreDevice display stream, and the helper is installed.
        var deviceStream = false
        /// This Mac decodes HEVC 4:4:4 in hardware.
        var decodes444 = false
        /// macOS lists the device's screen for capture (USB only, needs camera access).
        var capture = false
        /// The device has a display to take screenshots of.
        var screenshots = true

        func offers(_ candidate: MirrorCandidate) -> Bool {
            guard links.contains(candidate.link) else { return false }
            switch candidate.kind {
            case .remoteDesktop: return deviceStream && decodes444
            case .standard: return deviceStream
            case .capture: return capture && candidate.link == .usb
            case .screenshots: return screenshots
            }
        }
    }

    enum Action: Equatable, Sendable {
        /// Start `candidate` while the current source keeps going.
        case start(MirrorCandidate)
        /// Stop the current stream, then start `candidate` (they cannot run together).
        case replace(stop: MirrorCandidate, start: MirrorCandidate)
        /// Stop a source that is no longer wanted.
        case stop(MirrorCandidate)
    }

    struct Failure: Equatable, Sendable {
        /// Failures in a row; none when the source only waits for another viewer to finish.
        var count: Int
        var retryAt: Double
        var reason: String
    }

    var firstRetry = 15.0
    var longestRetry = 600.0
    var longestBusyRetry = 60.0
    /// A source that stops by itself sooner than this after its first picture has failed.
    var probation = 30.0
    /// How long a starting source may take to show its first picture.
    var startTimeout = 8.0

    private(set) var current: MirrorCandidate?
    /// When `current` showed its first picture.
    private(set) var currentSince = 0.0
    private(set) var pending: (candidate: MirrorCandidate, since: Double)?
    private(set) var failures: [MirrorCandidate: Failure] = [:]
    /// How often in a row the device's stream server was busy with another viewer's stream.
    private var busyRounds = 0

    /// Every candidate, best first.
    static let order: [MirrorCandidate] = MirrorLink.allCases.flatMap { link in
        MirrorSourceKind.allCases.map { MirrorCandidate(link, $0) }
    }

    /// The best candidate that is offered and not waiting out a failure.
    func best(_ availability: Availability, at time: Double) -> MirrorCandidate? {
        Self.order.first { availability.offers($0) && (failures[$0]?.retryAt ?? -.infinity) <= time }
    }

    /// Whether a sharper stream profile than the one of `candidate`, which is running, may be tried.
    func offersSharperStream(than candidate: MirrorCandidate, _ availability: Availability, at time: Double) -> Bool {
        guard let best = best(availability, at: time), best.link == candidate.link else { return false }
        return best.kind.isDeviceStream && best.kind < candidate.kind
    }

    /// Why the source in use is not the best one this device and Mac could offer, if it is not.
    func reason(_ availability: Availability, at time: Double) -> String? {
        guard let current else { return nil }
        let better = Self.order.prefix { $0 != current }.filter { availability.offers($0) && $0.link == current.link }
        return better.compactMap { failures[$0]?.reason }.first
    }

    /// What to do now. Call it whenever availability changes, a source reports, and now and then.
    mutating func decide(_ availability: Availability, at time: Double) -> Action? {
        if let current, !availability.offers(current) {
            // The link or the source went away under it.
            self.current = nil
        }
        if let (candidate, since) = pending {
            if !availability.offers(candidate) {
                pending = nil
            } else if time - since > startTimeout {
                pending = nil
                fail(candidate, reason: "No picture within \(Int(startTimeout)) s", at: time)
                return .stop(candidate)
            } else {
                return nil
            }
        }
        guard let target = best(availability, at: time), target != current else { return nil }
        if let current, !Self.precedes(target, current) { return nil }
        pending = (target, time)
        if let current, current.kind.isDeviceStream, target.kind.isDeviceStream {
            return .replace(stop: current, start: target)
        }
        return .start(target)
    }

    /// `candidate` showed its first picture: it becomes the source. Returns the source to stop.
    mutating func started(_ candidate: MirrorCandidate, at time: Double) -> MirrorCandidate? {
        guard pending?.candidate == candidate else { return nil }
        pending = nil
        let previous = current
        current = candidate
        currentSince = time
        if candidate.kind.isDeviceStream {
            // The stream server is free: what waited only for that need not wait any longer.
            busyRounds = 0
            failures = failures.filter { $0.value.count > 0 }
        }
        return previous == candidate ? nil : previous
    }

    /// `candidate` stopped without failing (its link went away, or it was asked to stop): it is no
    /// longer the source, and nothing counts against it.
    mutating func ended(_ candidate: MirrorCandidate) {
        if pending?.candidate == candidate { pending = nil }
        if current == candidate { current = nil }
    }

    /// `candidate` stopped by itself. Without a picture, or soon after its first one, it has failed:
    /// a source that dies every time after a second would otherwise start over for ever. After a
    /// longer run nothing counts against it, and it is tried again at once.
    mutating func stopped(_ candidate: MirrorCandidate, reason: String, at time: Double) {
        if current == candidate, time - currentSince > probation {
            ended(candidate)
        } else {
            failed(candidate, reason: reason, at: time)
        }
    }

    /// The device's stream server stays busy with another viewer's stream. Neither profile can be
    /// had on `link`, so both wait; a longer pause one of them is waiting out already stays.
    mutating func busy(on link: MirrorLink, reason: String, at time: Double) {
        busyRounds += 1
        let retryAt = time + min(longestBusyRetry, firstRetry * pow(2, Double(busyRounds - 1)))
        for kind in MirrorSourceKind.allCases where kind.isDeviceStream {
            let candidate = MirrorCandidate(link, kind)
            ended(candidate)
            let earlier = failures[candidate]
            if let earlier, earlier.retryAt >= retryAt { continue }
            failures[candidate] = Failure(count: earlier?.count ?? 0, retryAt: retryAt, reason: reason)
        }
    }

    /// Whatever went wrong before has no bearing on what comes next.
    mutating func forgetFailures() {
        failures = [:]
        busyRounds = 0
    }

    /// `candidate` stopped delivering or could not start.
    mutating func failed(_ candidate: MirrorCandidate, reason: String, at time: Double) {
        if pending?.candidate == candidate { pending = nil }
        if current == candidate { current = nil }
        fail(candidate, reason: reason, at: time)
    }

    /// `candidate` ran well for a while: forget its failures.
    mutating func healthy(_ candidate: MirrorCandidate) {
        failures[candidate] = nil
    }

    private mutating func fail(_ candidate: MirrorCandidate, reason: String, at time: Double) {
        let count = (failures[candidate]?.count ?? 0) + 1
        let pause = min(longestRetry, firstRetry * pow(2, Double(count - 1)))
        failures[candidate] = Failure(count: count, retryAt: time + pause, reason: reason)
    }

    private static func precedes(_ lhs: MirrorCandidate, _ rhs: MirrorCandidate) -> Bool {
        (order.firstIndex(of: lhs) ?? .max) < (order.firstIndex(of: rhs) ?? .max)
    }
}

/// Watches a running Remote Desktop stream and says when the link cannot carry it: when for
/// `patience` seconds in a row more than `lossLimit` of the packets are lost or the picture
/// freezes for longer than `freezeLimit`. One bad second does not count; a good one starts over.
/// It watches a standard stream too, to say when that has been good for long enough to try the
/// Remote Desktop profile again.
struct ProfileAdaptation: Sendable {
    var lossLimit = 0.02
    var freezeLimit = 0.5
    var patience = 3
    /// Seconds a stream must run well before its past failures are forgotten.
    var settle = 60.0
    private(set) var badSeconds = 0
    private var goodSince: Double?
    private var settledAt: Double?

    /// Whether every second was good for the last `seconds`.
    func isGood(for seconds: Double, at time: Double) -> Bool {
        goodSince.map { time - $0 >= seconds } ?? false
    }

    enum Verdict: Equatable, Sendable {
        case keep
        /// The stream has been fine for `settle` seconds.
        case settled
        case downgrade(reason: String)
    }

    mutating func second(_ statistics: DeviceStreamStatistics, at time: Double) -> Verdict {
        let lossy = statistics.lossFraction > lossLimit
        let frozen = statistics.longestGapMilliseconds > freezeLimit * 1000
        guard lossy || frozen else {
            badSeconds = 0
            let since = goodSince ?? time
            goodSince = since
            guard time - (settledAt ?? since) >= settle else { return .keep }
            settledAt = time
            return .settled
        }
        goodSince = nil
        settledAt = nil
        badSeconds += 1
        guard badSeconds >= patience else { return .keep }
        badSeconds = 0
        if lossy {
            return .downgrade(reason: String(format: "%.0f %% of packets lost", statistics.lossFraction * 100))
        }
        return .downgrade(reason: String(format: "picture froze for %.1f s", statistics.longestGapMilliseconds / 1000))
    }
}
