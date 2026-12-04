import Foundation
import Observation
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

    /// The socket agents connect to, when the server has one.
    let address: URL?

    private let server: any AgentServer
    private let defaults: UserDefaults
    @ObservationIgnored private var statusTask: Task<Void, Never>?
    @ObservationIgnored private var lastTransition: Task<Void, Never>?

    init(server: any AgentServer, address: URL? = nil, defaults: UserDefaults = .standard) {
        self.server = server
        self.address = address
        self.defaults = defaults
        self.status = server.status
        self.isEnabled = defaults.bool(forKey: Self.enabledKey)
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
    }

    func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        defaults.set(enabled, forKey: Self.enabledKey)
        transition(to: enabled)
    }

    var statusText: String {
        if let startError { return "Could not start: \(startError)" }
        switch status {
        case .stopped: return isEnabled ? "Starting…" : "Off"
        case .running(let count):
            let agents = switch count {
            case 0: "no agents connected"
            case 1: "1 agent connected"
            default: "\(count) agents connected"
            }
            guard let addressText else { return "Running · \(agents)" }
            return "Running at \(addressText) · \(agents)"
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
                } catch {
                    self?.startError = error.localizedDescription
                }
            } else {
                await server.stop()
                self?.startError = nil
            }
        }
    }
}
