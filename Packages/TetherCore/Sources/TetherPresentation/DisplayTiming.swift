import AppKit

/// When a display refreshes.
public struct DisplayTiming: Sendable, Equatable {
    /// Which display it is.
    public var id: CGDirectDisplayID
    /// The time of any refresh, on `HostClock`.
    public var refresh: TimeInterval
    /// Seconds from one refresh to the next. A display that refreshes when there is something new to show,
    /// as ProMotion does, does so a whole number of its shortest intervals after the last time.
    public var interval: TimeInterval

    public init(id: CGDirectDisplayID, refresh: TimeInterval, interval: TimeInterval) {
        self.id = id
        self.refresh = refresh
        self.interval = interval
    }

    /// Nil for a display that does not say.
    @MainActor
    public init?(_ screen: NSScreen) {
        guard screen.minimumRefreshInterval > 0,
              let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID
        else { return nil }
        self.init(id: id, refresh: screen.lastDisplayUpdateTimestamp, interval: screen.minimumRefreshInterval)
    }

    /// A display at one of its refresh rates.
    struct Mode: Equatable {
        var id: CGDirectDisplayID
        var refreshesPerSecond: Int
    }

    /// What was learned about when in the refresh frames come holds for this one only.
    var mode: Mode { Mode(id: id, refreshesPerSecond: Int((1 / interval).rounded())) }

    /// How long after a refresh `time` is.
    func phase(of time: TimeInterval) -> TimeInterval {
        (time - refresh).wrapped(to: interval)
    }
}

extension TimeInterval {
    /// This time in 0..<interval, a whole number of intervals away.
    func wrapped(to interval: TimeInterval) -> TimeInterval {
        let rest = truncatingRemainder(dividingBy: interval)
        return rest < 0 ? rest + interval : rest
    }

    /// The same, but in -interval / 2..<interval / 2: the short way round, as a refresh ends where the next
    /// one starts.
    func closestToZero(modulo interval: TimeInterval) -> TimeInterval {
        (self + interval / 2).wrapped(to: interval) - interval / 2
    }
}
