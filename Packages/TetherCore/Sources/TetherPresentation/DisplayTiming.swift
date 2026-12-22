import AppKit

/// When a display that refreshes at a steady rate refreshes.
public struct DisplayTiming: Sendable, Equatable {
    /// Which display it is: what one mirror learns about a display, the others on it use too.
    public var id: CGDirectDisplayID
    /// The time of any refresh, on `HostClock`.
    public var refresh: TimeInterval
    /// Seconds from one refresh to the next.
    public var interval: TimeInterval

    public init(id: CGDirectDisplayID, refresh: TimeInterval, interval: TimeInterval) {
        self.id = id
        self.refresh = refresh
        self.interval = interval
    }

    /// Nil for a display that refreshes when there is something new to show, as ProMotion does.
    @MainActor
    public init?(_ screen: NSScreen) {
        guard screen.minimumRefreshInterval == screen.maximumRefreshInterval, screen.minimumRefreshInterval > 0,
              let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID
        else { return nil }
        self.init(id: id, refresh: screen.lastDisplayUpdateTimestamp, interval: screen.minimumRefreshInterval)
    }

    /// How long after a refresh `time` is.
    func phase(of time: TimeInterval) -> TimeInterval {
        (time - refresh).wrapped(to: interval)
    }
}
