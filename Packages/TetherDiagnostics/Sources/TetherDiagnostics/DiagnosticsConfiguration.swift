import Foundation

/// What an export collects and from where. The app passes its own values; the command uses the defaults.
public struct DiagnosticsConfiguration: Sendable {
    /// An agent that can be set up to use Tether's MCP server: where its configuration is and the
    /// text that shows Tether's entry is in it.
    public struct AgentTarget: Sendable, Hashable {
        public var name: String
        /// A path; a leading `~` means the home folder.
        public var configPath: String
        public var marker: String

        public init(name: String, configPath: String, marker: String) {
            self.name = name
            self.configPath = configPath
            self.marker = marker
        }

        /// The agents `AgentSetup` writes commands and JSON for: Claude Code (`claude mcp add
        /// --scope user` writes `~/.claude.json`), Codex (`~/.codex/config.toml`) and the clients
        /// that take an `mcpServers` entry (Cursor, VS Code). The marker is the name of Tether's
        /// stdio helper, which every entry's command ends with.
        public static let defaults: [AgentTarget] = [
            AgentTarget(name: "Claude Code", configPath: "~/.claude.json", marker: "tether-mcp"),
            AgentTarget(name: "Codex", configPath: "~/.codex/config.toml", marker: "tether-mcp"),
            AgentTarget(name: "Cursor", configPath: "~/.cursor/mcp.json", marker: "tether-mcp"),
            AgentTarget(name: "VS Code", configPath: "~/Library/Application Support/Code/User/mcp.json", marker: "tether-mcp"),
        ]
    }

    /// Shown in the first section; the app passes its own, the command says it does not know.
    public var appName = "Tether"
    public var appVersion = "unknown"
    public var appBuild = "unknown"
    public var bundleIdentifier = "dev.tether.Tether"

    /// The app's own defaults (`UserDefaults.persistentDomain`), as strings. Keys that look secret
    /// and system keys are left out. See `SettingsValue.strings(from:)`.
    public var settings: [String: String] = [:]

    public var agents: [AgentTarget] = AgentTarget.defaults

    /// Tether's folder in `~/Library/Application Support` (listed by name, size and date only).
    public var applicationSupportPath: String
    /// The agent server's Unix socket. Looked at, never connected to.
    public var socketPath: String
    /// Folders in the application support folder that hold network captures; they are not listed.
    public var excludedFolderNames: [String] = ["Network"]

    /// Process names the logs and crash reports are filtered by.
    public var processNames: [String] = ["Tether", "tether-mcp", "tether"]
    /// Log subsystems starting with this are kept.
    public var subsystemPrefix = "dev.tether"

    /// More strings to remove: the app passes the names of the real devices it knows.
    public var extraRedactions: [String] = []

    public var includeLogs = true
    public var logHours = 24
    /// The newest this many bytes of the log are kept.
    public var logByteLimit = 5 * 1024 * 1024
    /// Crash reports: the newest this many, from the last this many days.
    public var crashReportLimit = 10
    public var crashReportDays = 30
    /// Where crash reports are; nil: `~/Library/Logs/DiagnosticReports`.
    public var diagnosticReportsPath: String?

    /// How long one source may take (ten seconds); a source that takes longer is cut off.
    public var sourceTimeout: Duration = .seconds(10)
    /// Per-source time-outs by source id. `log show` needs a minute for a day of a busy Mac's
    /// log (37 s measured for 75 MB), so the logs get that, not ten seconds.
    public var timeoutOverrides: [String: Duration] = ["logs": .seconds(60)]

    public var identity: HostIdentity
    public var environment: [String: String]
    public var runner: any CommandRunner
    /// Reads the log of this process when `log show` fails.
    public var logStore: any LogStoreReader
    public var now: @Sendable () -> Date

    public init(
        identity: HostIdentity = .current(),
        environment: [String: String] = ProcessInfo.processInfo.environment,
        runner: any CommandRunner = ProcessRunner(),
        logStore: any LogStoreReader = OSLogStoreReader(),
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.identity = identity
        self.environment = environment
        self.runner = runner
        self.logStore = logStore
        self.now = now
        let support = identity.homePath + "/Library/Application Support/Tether"
        applicationSupportPath = support
        if let override = environment["TETHER_MCP_SOCKET"], !override.isEmpty {
            socketPath = override
        } else {
            socketPath = support + "/mcp.sock"
        }
    }

    /// How long the source with this id may take.
    public func timeout(for sourceID: String) -> Duration { timeoutOverrides[sourceID] ?? sourceTimeout }
}

/// Turns what a defaults domain holds into the strings the settings section shows.
public enum SettingsValue {
    /// Every value as text: dates in ISO 8601, data as its size, collections in braces and brackets.
    public static func strings(from values: [String: Any]) -> [String: String] {
        values.mapValues { string(for: $0) }
    }

    static func string(for value: Any) -> String {
        switch value {
        case let value as String: return value
        case let value as Date: return formatDate(value)
        case let value as Data: return "<\(value.count) bytes>"
        case let value as URL: return value.absoluteString
        case let value as NSNumber:
            // A stored 1 is not `true`: only a real boolean is written as one.
            return CFGetTypeID(value) == CFBooleanGetTypeID() ? (value.boolValue ? "true" : "false") : value.stringValue
        case let value as [Any]: return "[" + value.map { string(for: $0) }.joined(separator: ", ") + "]"
        case let value as [String: Any]:
            let items = value.keys.sorted().filter { !SettingsSource.looksSecret($0) }
                .map { "\($0): \(string(for: value[$0] as Any))" }
            return "{" + items.joined(separator: ", ") + "}"
        default: return String(describing: value)
        }
    }
}
