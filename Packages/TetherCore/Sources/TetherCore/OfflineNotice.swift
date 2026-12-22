/// One group of what the offline notice does in the app under test, as the app's copy of it
/// confirmed that it works there.
public enum OfflineNoticePart: String, Sendable, Hashable, CaseIterable, Comparable {
    /// Open connections to other hosts close, and new ones fail with "network is down".
    case sockets
    /// `SCNetworkReachability` reads and callbacks report no connection.
    case reachability
    /// `nw_path_get_status` and `nw_path_monitor` update handlers report no connection.
    case paths
    /// Swift's `NWPathMonitor` and `NWPath.status` report no connection. Confirmed only once the
    /// app's own calls went through the notice.
    case swiftPaths = "swift_paths"

    /// What "the app was told" promises: these three.
    public static let promised: Set<OfflineNoticePart> = [.sockets, .reachability, .paths]

    public static func < (lhs: Self, rhs: Self) -> Bool {
        allCases.firstIndex(of: lhs)! < allCases.firstIndex(of: rhs)!
    }
}

/// What the app confirmed after a change: which groups of the notice work in it.
public struct OfflineNoticeConfirmation: Sendable, Hashable {
    public var parts: Set<OfflineNoticePart>

    public init(parts: Set<OfflineNoticePart>) {
        self.parts = parts
    }

    /// Whether the app was told as the guide promises: every promised group works.
    public var told: Bool { parts.isSuperset(of: OfflineNoticePart.promised) }
}

/// Telling the app under test on a simulator that it is offline, beside or instead of the
/// network filter that blocks the whole simulator (`TetherSimulator`'s `OfflineNoticeLibrary`).
public protocol OfflineNoticeSimulation: Sendable {
    /// Restarts `bundleID` with the offline notice loaded, online. The notice acts in that app
    /// only, and only until the app ends.
    func launchAppWithOfflineNotice(bundleID: String) async throws

    /// Takes the app launched with the notice offline or back online, and returns what the app
    /// confirmed within `timeout`, or nil when it confirmed nothing.
    func setOfflineNotice(offline: Bool, timeout: Duration) async -> OfflineNoticeConfirmation?

    /// Whether the process launched with the notice still runs. The app launched again by anyone
    /// else does not carry the notice, and is online.
    func offlineNoticeAppRuns() -> Bool

    /// Brings the app back online and removes the state, whatever happened before. Safe to call
    /// when no app was launched with the notice.
    func clearOfflineNotice()
}
