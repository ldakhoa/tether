import Foundation

/// One connected agent (an MCP client such as Claude Code).
public struct AgentClient: Identifiable, Hashable, Sendable, Codable {
    /// Identifies the connection, not the product: two Claude Code windows are two clients.
    public let id: UUID
    public var name: String
    public var version: String?

    /// The name an agent has until it says who it is (the core's default).
    public static let unknownName = "Unknown agent"

    /// Whether the agent said who it is, so its name can stand for it.
    public var isIdentified: Bool {
        !name.isEmpty && name != Self.unknownName
    }

    public init(id: UUID = UUID(), name: String, version: String? = nil) {
        self.id = id
        self.name = name
        self.version = version
    }
}

extension AgentClient {
    /// The id the core's client id stands for: a UUID string as is, or the 32 hex digits without
    /// dashes that paired remote clients (browsers, the iOS app) are known by. The same string
    /// always gives the same id, so the host can tell a paired client's calls from an agent's.
    /// Nil for anything else.
    public static func id(fromCoreID coreID: String) -> UUID? {
        if let id = UUID(uuidString: coreID) { return id }
        let hex = Array(coreID)
        guard hex.count == 32, hex.allSatisfy(\.isHexDigit) else { return nil }
        let dashed = [0..<8, 8..<12, 12..<16, 16..<20, 20..<32].map { String(hex[$0]) }.joined(separator: "-")
        return UUID(uuidString: dashed)
    }
}

/// One tool call made by an agent. The server publishes it when the call starts, then again
/// with the same `id` when it finishes.
public struct AgentActivity: Identifiable, Hashable, Sendable, Codable {
    public enum Outcome: Hashable, Sendable, Codable {
        case running
        case succeeded
        case failed(String)
        /// The user refused the approval prompt.
        case denied
    }

    public let id: UUID
    public var client: AgentClient
    /// Tool name as the agent called it, e.g. "tap".
    public var tool: String
    /// One line a person can scan, e.g. "Tap “Sign In” at (196, 540)".
    public var summary: String
    public var deviceID: DeviceID?
    public var startedAt: Date
    public var finishedAt: Date?
    public var outcome: Outcome

    public init(
        id: UUID = UUID(),
        client: AgentClient,
        tool: String,
        summary: String,
        deviceID: DeviceID? = nil,
        startedAt: Date = .now,
        finishedAt: Date? = nil,
        outcome: Outcome = .running
    ) {
        self.id = id
        self.client = client
        self.tool = tool
        self.summary = summary
        self.deviceID = deviceID
        self.startedAt = startedAt
        self.finishedAt = finishedAt
        self.outcome = outcome
    }

    /// The tool a live view of the screen calls for each frame (`tether watch`).
    public static let watchFrameTool = "watch_frame"

    /// A run of `watch_frame` calls: someone watching the screen, which the core lists as one
    /// entry while frames keep coming (running) and finishes a few seconds after the last. The
    /// list shows it like any call; it does not make the device count as being acted on, since
    /// a view sends nothing to the device.
    public var isWatchingScreen: Bool { tool == Self.watchFrameTool }
}

/// A tool call that needs the user's permission before it runs (installs, removals…).
public struct ApprovalRequest: Identifiable, Hashable, Sendable, Codable {
    public let id: UUID
    public var client: AgentClient
    public var tool: String
    /// The question, e.g. "Install Notes.app on iPhone 17?"
    public var title: String
    public var detail: String?
    public var deviceID: DeviceID?
    /// The action erases data that cannot be got back (uninstalling an app, resetting the
    /// keychain, deleting a simulator). The core decides this (`Tool::erases_data`). Such a
    /// request is asked every time: never offer "always", never remember it, never answer it
    /// ahead of time.
    public var erasesData: Bool
    /// The call is asked every time, whatever the person chose before (`Tool::asking`): an
    /// action that erases data, and one the person may stop being asked about ("Run scripts in
    /// web views", "Copy Mac files into apps"). The core decides this per call. Only a "Don't ask
    /// again" for this agent and `actionKey` covers a request that does not erase data; the
    /// session, an earlier Allow Once, `--allow all` and the switch for risky actions never do.
    public var askedEveryTime: Bool
    /// What an agent and action are remembered by: the tool's name, except that copying a file
    /// from this Mac into an app (`write_app_file` with `source`) has a key of its own, so an
    /// "always" for plain `write_app_file` does not cover it.
    public var actionKey: String

    /// Asked every time, and the person may save "Don't ask again" for this agent and action
    /// (`Asking::can_stop_asking` in the core): running scripts in web views and copying Mac files
    /// into apps. Never for an action that erases data, nor for opening browser pairing, which is
    /// answered each time and covered only by `tether headless --allow` naming it.
    public var canStopAsking: Bool

    public init(
        id: UUID = UUID(),
        client: AgentClient,
        tool: String,
        title: String,
        detail: String? = nil,
        deviceID: DeviceID? = nil,
        erasesData: Bool = false,
        askedEveryTime: Bool? = nil,
        actionKey: String? = nil,
        canStopAsking: Bool? = nil
    ) {
        self.id = id
        self.client = client
        self.tool = tool
        self.title = title
        self.detail = detail
        self.deviceID = deviceID
        self.erasesData = erasesData
        self.askedEveryTime = askedEveryTime ?? erasesData
        self.actionKey = actionKey ?? tool
        self.canStopAsking = canStopAsking ?? (self.askedEveryTime && !erasesData)
    }
}

public enum ApprovalDecision: String, Sendable, Codable {
    case allowOnce
    /// Allow this tool for this client until it disconnects.
    case allowForSession
    /// Allow this kind of action from now on. The provider remembers it and stops asking; to
    /// the server it means the same as `allowForSession`.
    case allowAlways
    case deny
    /// The provider answered without asking: the person allowed this agent and action earlier.
    /// The call runs once, and the activity list says why.
    case allowedEarlier
    /// The provider answered without asking: the person turned off the questions for risky
    /// actions. The call runs once, and the activity list says why.
    case allowedWithoutAsking
}

/// Asks the user. The app implements this with a dialog; headless hosts supply a fixed policy.
public protocol ApprovalProvider: Sendable {
    func decide(_ request: ApprovalRequest) async -> ApprovalDecision
}

/// Fixed approval policy for tests and headless use.
public struct FixedApprovalProvider: ApprovalProvider {
    public let decision: ApprovalDecision

    public init(_ decision: ApprovalDecision) {
        self.decision = decision
    }

    public func decide(_ request: ApprovalRequest) async -> ApprovalDecision { decision }
}

public enum AgentServerStatus: Hashable, Sendable {
    case stopped
    case running(clientCount: Int)
    case failed(String)
}

/// The server agents connect to. `TetherAgent` implements it; the app turns it on and off and
/// renders its activity.
public protocol AgentServer: AnyObject, Sendable {
    var status: AgentServerStatus { get }

    func start() async throws
    func stop() async

    /// Closes every agent connection at once and keeps listening, so the agents can connect
    /// again. Their calls in flight end, and their pending approvals and requests for the
    /// person's turn are withdrawn. Does nothing when the server is not running.
    func disconnectAll() async

    /// Forget the screen and its refs when the app deletes a device.
    func retireDeviceRefs(_ id: DeviceID)

    /// Yields the current status immediately, then every change.
    func statusUpdates() -> AsyncStream<AgentServerStatus>

    /// Yields every `AgentActivity` from now on (no replay), once when a call starts and once
    /// when it finishes.
    func activity() -> AsyncStream<AgentActivity>
}

extension AgentServer {
    public func retireDeviceRefs(_ id: DeviceID) {}
}
