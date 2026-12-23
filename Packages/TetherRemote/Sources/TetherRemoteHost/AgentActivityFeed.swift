#if os(macOS)
import Foundation
import Synchronization
import TetherCore
import TetherRemoteKit

/// The host's MCP server as a paired browser's Agent tab and MCP pill see it: whether it is on,
/// how many agents are connected, the recent tool calls, which devices an agent is acting on, and
/// how to connect an agent to this host.
///
/// Make one when the host starts, before remote control is turned on, so a browser that connects
/// later still gets the calls made before it (the agent server does not replay them). Hand it to
/// `RemoteControlServer(agents:)`; each browser session that asks (`subscribeAgents`, protocol
/// version 6) is sent the recent list and then every change.
///
/// A browser gets what the Mac's own Activity list shows and nothing more: the tool, the one-line
/// summary, the device, the times and the outcome. Never the arguments, and never the agent's name.
public final class AgentActivityFeed: Sendable {
    /// How many calls are kept and sent to a browser that connects.
    public static let capacity = 100
    /// How long a device counts as acted on after an agent's last event on it, as on the Mac.
    public static let recentWindow: Duration = .seconds(4)

    /// What changed, for the sessions that send it on.
    enum Change: Sendable {
        case status
        case activity(AgentActivity)
        /// A device's window may have passed: work out the driving devices again.
        case expired
    }

    struct Entry: Sendable {
        var activity: AgentActivity
        /// When the host last heard about the call, on its own clock.
        var receivedAt: ContinuousClock.Instant
    }

    private struct State {
        /// Newest first.
        var entries: [Entry] = []
        var status: AgentServerStatus
    }

    /// The timers waiting to say a device's window has passed, each under its own number.
    private struct Expiries {
        var nextID = 0
        var pending: [Int: Task<Void, Never>] = [:]
    }

    private let state: Mutex<State>
    private let changes = Broadcaster<Change>(delivery: .everyValue, replaysLatest: false)
    /// The tasks that follow the server's status and activity for as long as the feed lives.
    private let followers = Mutex<[Task<Void, Never>]>([])
    private let expiries = Mutex(Expiries())
    private let capacity: Int
    private let window: Duration
    /// The server's socket, with the home folder shortened to "~", as the Mac's server row shows it.
    let address: String?
    /// How to connect each kind of agent to this host.
    let setup: [RemoteAgentSetup]

    /// - Parameters:
    ///   - server: the agent server whose status and activity to follow.
    ///   - address: the socket agents connect to, shown in the server row.
    ///   - helper: the `tether-mcp` helper an agent runs to reach this host.
    ///   - environment: set for the helper when an agent starts it; the standalone host passes
    ///     `TETHER_MCP_SOCKET` when it listens somewhere other than the app's socket.
    public convenience init(server: any AgentServer, address: URL?, helper: URL, environment: [String: String] = [:]) {
        self.init(server: server, address: address, helper: helper, environment: environment, capacity: Self.capacity, window: Self.recentWindow)
    }

    init(server: any AgentServer, address: URL?, helper: URL, environment: [String: String], capacity: Int, window: Duration) {
        self.capacity = capacity
        self.window = window
        self.address = address.map { ($0.path(percentEncoded: false) as NSString).abbreviatingWithTildeInPath }
        self.setup = AgentSetup.Client.allCases.map { client in
            RemoteAgentSetup(
                client: client.displayName,
                snippet: AgentSetup.snippet(for: client, executableURL: helper, environment: environment),
                hint: client.snippetHint
            )
        }
        state = Mutex(State(status: server.status))
        // Subscribed before this returns, so nothing the server sends from now on is missed.
        let statuses = server.statusUpdates()
        let activities = server.activity()
        followers.withLock { tasks in
            tasks.append(Task { [weak self] in
                for await status in statuses {
                    guard let self else { return }
                    self.state.withLock { $0.status = status }
                    self.changes.send(.status)
                }
            })
            tasks.append(Task { [weak self] in
                for await activity in activities {
                    guard let self else { return }
                    self.record(activity)
                }
            })
        }
    }

    deinit {
        for task in followers.withLock({ $0 }) { task.cancel() }
        for task in expiries.withLock({ $0.pending.values }) { task.cancel() }
    }

    var status: AgentServerStatus { state.withLock { $0.status } }

    /// How many expiry timers are waiting. A timer is let go as soon as it fires, so this is the
    /// number of finished calls on a device still inside the window.
    var pendingExpiryCount: Int { expiries.withLock { $0.pending.count } }

    /// The calls kept, newest first.
    var entries: [Entry] { state.withLock { $0.entries } }

    /// Every change from now on. Subscribe before reading `entries`, so nothing falls between.
    func updates() -> AsyncStream<Change> { changes.stream() }

    func record(_ activity: AgentActivity, receivedAt now: ContinuousClock.Instant = .now) {
        state.withLock { state in
            let entry = Entry(activity: activity, receivedAt: now)
            if let index = state.entries.firstIndex(where: { $0.activity.id == activity.id }) {
                state.entries[index] = entry
            } else {
                state.entries.insert(entry, at: 0)
                if state.entries.count > capacity { state.entries.removeLast(state.entries.count - capacity) }
            }
        }
        changes.send(.activity(activity))
        // A finished call keeps its device driving for the window; say when that has passed.
        guard activity.deviceID != nil, activity.outcome != .running, !activity.isWatchingScreen else { return }
        let window = self.window
        // Each timer lets go of its own entry when it ends, cancelled or not: a task that has
        // finished is never "cancelled", so nothing else would ever remove it, and the feed lives
        // as long as the host. It is made while the lock is held, so it cannot look for its entry
        // before the entry is there.
        expiries.withLock { expiries in
            let id = expiries.nextID
            expiries.nextID += 1
            expiries.pending[id] = Task { [weak self] in
                try? await Task.sleep(for: window)
                self?.expiries.withLock { $0.pending[id] = nil }
                guard !Task.isCancelled else { return }
                self?.changes.send(.expired)
            }
        }
    }

    /// The devices an agent is acting on now or acted on within the window, like the Mac's
    /// `activeDevices`, leaving out calls from the paired clients in `excluded` (a browser's own
    /// debugging tools are not an agent driving the device). Sorted, so a change is easy to spot.
    func driving(excluding excluded: Set<UUID>, now: ContinuousClock.Instant = .now) -> [String] {
        let entries = self.entries
        var latest: [DeviceID: Entry] = [:]
        // Newest first: the first entry per device is its latest call.
        // Watching the screen sends nothing to the device: it is listed, but drives nothing.
        for entry in entries where !excluded.contains(entry.activity.client.id) && !entry.activity.isWatchingScreen {
            guard let deviceID = entry.activity.deviceID, latest[deviceID] == nil else { continue }
            latest[deviceID] = entry
        }
        return latest.filter { _, entry in
            entry.activity.outcome == .running || now - entry.receivedAt < window
        }
        .keys.map(\.rawValue).sorted()
    }

    /// When an agent last used the device, as far as the kept calls tell; `now` while a call on it
    /// runs, or one that has not said which device it is for.
    public func lastUse(of deviceID: DeviceID, now: ContinuousClock.Instant = .now) -> ContinuousClock.Instant? {
        var latest: ContinuousClock.Instant?
        for entry in entries where entry.activity.deviceID == deviceID || entry.activity.deviceID == nil {
            if entry.activity.outcome == .running { return now }
            if entry.activity.deviceID != nil { latest = max(latest ?? entry.receivedAt, entry.receivedAt) }
        }
        return latest
    }

    /// The server row: status, agents connected and the socket.
    var server: RemoteAgentServer {
        let status: RemoteAgentServerStatus = switch self.status {
        case .stopped: .stopped
        case .running(let count): .running(agents: UInt32(clamping: count))
        case .failed(let message): .failed(message)
        }
        return RemoteAgentServer(status: status, address: address)
    }

    /// One call as a browser sees it.
    static func remote(_ activity: AgentActivity, byThisClient: Bool) -> RemoteActivity {
        let outcome: RemoteActivityOutcome = switch activity.outcome {
        case .running: .running
        case .succeeded: .succeeded
        case .failed(let message): .failed(message)
        case .denied: .denied
        }
        return RemoteActivity(
            id: activity.id.uuidString, tool: activity.tool, summary: activity.summary,
            deviceId: activity.deviceID?.rawValue,
            startedAtMs: milliseconds(activity.startedAt),
            finishedAtMs: activity.finishedAt.map(milliseconds),
            outcome: outcome, byThisClient: byThisClient
        )
    }

    private static func milliseconds(_ date: Date) -> UInt64 {
        UInt64(clamping: Int64((date.timeIntervalSince1970 * 1000).rounded()))
    }
}
#endif
