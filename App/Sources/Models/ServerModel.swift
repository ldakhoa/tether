import Foundation
import Observation
import TetherAgent
import TetherCore

/// The MCP server switch. The choice is persisted, and the server comes back on at launch if it
/// was on when the app quit.
@MainActor
@Observable
final class ServerModel {
    static let enabledKey = "MCPServerEnabled"

    private(set) var status: AgentServerStatus
    private(set) var isEnabled: Bool
    /// Why the last start failed, when `start()` threw rather than reporting `.failed`.
    private(set) var startError: String?
    private(set) var socketInUse = false

    /// The address shown in the UI, including the example address in the demo.
    let address: URL?

    enum ClientEndpoint: Equatable, Sendable {
        case unavailable
        case stopped
        case listening(URL)
    }

    /// The demo reports a running server without ever binding its display address.
    /// Only the local listener can accept a bundled client. Observe status changes
    /// for the UI and recheck the listener itself when dispatching a command.
    var clientEndpoint: ClientEndpoint {
        guard let listener = server as? TetherAgentServer else { return .unavailable }
        guard isRunning, case .running = listener.status else { return .stopped }
        return .listening(listener.socketURL)
    }

    /// Headless (`tether headless`): the server is on for the whole run whatever the saved switch
    /// says, and the saved switch is neither changed nor followed.
    let isAlwaysOn: Bool

    private let server: any AgentServer
    private let defaults: UserDefaults
    @ObservationIgnored private var statusTask: Task<Void, Never>?
    @ObservationIgnored private var lastTransition: Task<Void, Never>?
    /// Follows the switch when something else changes it: `tether mcp on|off` writes the
    /// preference, which is how it works while the server is off.
    @ObservationIgnored private var switchObserver: DefaultsKeyObserver?

    init(
        server: any AgentServer, address: URL? = nil, defaults: UserDefaults = .standard,
        alwaysOn: Bool = LaunchOptions.current.headless != nil
    ) {
        self.server = server
        self.address = address
        self.defaults = defaults
        self.status = server.status
        self.isAlwaysOn = alwaysOn
        self.isEnabled = Self.startsAtLaunch(defaults: defaults, alwaysOn: alwaysOn)
    }

    /// Whether `start()` turns the server on.
    static func startsAtLaunch(defaults: UserDefaults, alwaysOn: Bool) -> Bool {
        alwaysOn || defaults.bool(forKey: enabledKey)
    }

    isolated deinit {
        statusTask?.cancel()
    }

    func start() {
        guard statusTask == nil else { return }
        let updates = server.statusUpdates()
        statusTask = Task { [weak self] in
            for await status in updates {
                self?.status = status
            }
        }
        if isEnabled { transition(to: true) }
        guard !isAlwaysOn else { return }
        switchObserver = DefaultsKeyObserver(defaults: defaults, key: Self.enabledKey) { [weak self] in
            self?.switchChangedOutside()
        }
    }

    /// The preference changed without `setEnabled`: follow it.
    private func switchChangedOutside() {
        let enabled = defaults.bool(forKey: Self.enabledKey)
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        transition(to: enabled)
    }

    func setEnabled(_ enabled: Bool) {
        guard !isAlwaysOn, enabled != isEnabled else { return }
        isEnabled = enabled
        defaults.set(enabled, forKey: Self.enabledKey)
        transition(to: enabled)
    }

    var statusText: String { statusText(address: addressText) }

    /// The status without the socket's path, for a narrow place that shows the path on a line of
    /// its own (`runningAddressText`), where one long line would be cut in the middle.
    var statusSummary: String { statusText(address: nil) }

    /// The socket's path while the server is running.
    var runningAddressText: String? {
        guard startError == nil, case .running = status else { return nil }
        return addressText
    }

    private func statusText(address: String?) -> String {
        if let startError { return "Could not start: \(startError)" }
        switch status {
        case .stopped: return isEnabled ? "Starting…" : "Off"
        case .running(let count):
            let agents = switch count {
            case 0: "no agents connected"
            case 1: "1 agent connected"
            default: "\(count) agents connected"
            }
            guard let address else { return "Running · \(agents)" }
            return "Running at \(address) · \(agents)"
        case .failed(let message): return "Failed: \(message)"
        }
    }

    /// The socket path, with the home folder shortened to "~".
    var addressText: String? {
        address.map { ($0.path(percentEncoded: false) as NSString).abbreviatingWithTildeInPath }
    }

    /// How many agents are connected now; 0 when the server is not running.
    var connectedAgentCount: Int {
        if case .running(let count) = status { count } else { 0 }
    }

    var isRunning: Bool {
        if case .running = status { true } else { false }
    }

    var isHealthy: Bool {
        if startError != nil { return false }
        if case .failed = status { return false }
        return true
    }

    /// The other host may still be serving an agent or a paired browser. Leave it running
    /// and retry only after the person has decided to finish that session.
    func retryAfterConflict() {
        guard isEnabled, socketInUse else { return }
        socketInUse = false
        transition(to: true)
    }

    private func transition(to enabled: Bool) {
        // Chain transitions so a quick off-on cannot run stop after start.
        let previous = lastTransition
        let server = server
        lastTransition = Task { [weak self] in
            await previous?.value
            if enabled {
                do {
                    try await server.start()
                    self?.startError = nil
                    self?.socketInUse = false
                } catch {
                    self?.startError = error.localizedDescription
                    self?.socketInUse = (error as? TetherAgentServerError)?.kind == .alreadyRunning
                }
            } else {
                await server.stop()
                self?.startError = nil
                self?.socketInUse = false
            }
        }
    }
}

/// Calls back on the main actor when one key of a defaults store changes, in this process or
/// another one.
final class DefaultsKeyObserver: NSObject, @unchecked Sendable {
    private let defaults: UserDefaults
    private let key: String
    private let changed: @MainActor () -> Void

    init(defaults: UserDefaults, key: String, changed: @escaping @MainActor () -> Void) {
        self.defaults = defaults
        self.key = key
        self.changed = changed
        super.init()
        defaults.addObserver(self, forKeyPath: key, options: [], context: nil)
    }

    deinit {
        defaults.removeObserver(self, forKeyPath: key, context: nil)
    }

    override func observeValue(
        forKeyPath keyPath: String?, of object: Any?, change: [NSKeyValueChangeKey: Any]?,
        context: UnsafeMutableRawPointer?
    ) {
        guard keyPath == key else { return }
        let changed = changed
        Task { @MainActor in changed() }
    }
}
