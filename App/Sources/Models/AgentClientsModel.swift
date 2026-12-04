import Foundation
import Observation
import TetherCore

/// Settings ▸ Agents ▸ Connect an Agent: which clients are on this Mac, which Tether connected,
/// and the Connect buttons' progress.
///
/// To say "connected" later without reading other tools' settings, it remembers which helper
/// path each client was connected with (in `store`, or in memory when there is none). When that
/// path is not the current helper's, the client points at another copy of Tether.
@MainActor
@Observable
final class AgentClientsModel {
    enum State: Equatable {
        /// Availability not known yet.
        case checking
        /// The client is not on this Mac; only copying works.
        case notFound
        /// On this Mac and not connected by Tether.
        case ready
        case connecting
        /// Connected with the current helper.
        case connected
        /// The client just opened Tether's install link; the person confirms it there.
        case handedOff
        /// An install link went to the client in an earlier session. Tether cannot see whether
        /// the person confirmed it, so this never becomes `connected`.
        case sent
        /// Connected with another helper path (the app was moved or another copy connected it).
        case otherCopy(path: String)
        case failed(String)
    }

    /// What Tether remembers about one client it connected.
    struct Connection: Codable, Equatable {
        var helperPath: String
        /// False when the client only received an install link and may not have confirmed it.
        var confirmed: Bool
    }

    /// The clients with a Connect button, in display order (Other clients only copies).
    static let connectableClients = AgentSetup.Client.allCases.filter { $0 != .manual }

    let executableURL: URL
    private(set) var available: [AgentSetup.Client: Bool] = [:]
    private(set) var connections: [AgentSetup.Client: Connection]
    /// This session's progress and outcomes, over what is remembered.
    private var activity: [AgentSetup.Client: State] = [:]

    private let service: any AgentConnectionService
    /// The agent server, for Disconnect All Agents. Nil closes nothing (previews).
    private let server: (any AgentServer)?
    private let store: UserDefaults?
    @ObservationIgnored private var refreshing: Task<Void, Never>?

    /// - Parameters:
    ///   - store: where connections are remembered; nil (the demo, the tests) keeps them in memory.
    ///   - connections: the connections to start with when the store holds none.
    ///   - server: the agent server that Disconnect All Agents closes the connections of.
    init(
        service: any AgentConnectionService,
        executableURL: URL,
        store: UserDefaults?,
        connections: [AgentSetup.Client: Connection] = [:],
        server: (any AgentServer)? = nil
    ) {
        self.service = service
        self.server = server
        self.executableURL = executableURL
        self.store = store
        self.connections = store.flatMap(Self.load(from:)) ?? connections
    }

    var helperPath: String { executableURL.path(percentEncoded: false) }

    func state(of client: AgentSetup.Client) -> State {
        if let activity = activity[client] { return activity }
        guard let available = available[client] else { return .checking }
        guard available else { return .notFound }
        guard let connection = connections[client] else { return .ready }
        if connection.helperPath != helperPath { return .otherCopy(path: connection.helperPath) }
        return connection.confirmed ? .connected : .sent
    }

    func snippet(for client: AgentSetup.Client) -> String {
        AgentSetup.snippet(for: client, executableURL: executableURL)
    }

    /// Looks again for every client. Called when a list shows.
    func refresh() {
        refreshing?.cancel()
        let service = service
        refreshing = Task { [weak self] in
            await withTaskGroup(of: (AgentSetup.Client, Bool).self) { group in
                for client in Self.connectableClients {
                    group.addTask { (client, await service.isAvailable(client)) }
                }
                for await (client, isAvailable) in group {
                    guard !Task.isCancelled else { return }
                    self?.available[client] = isAvailable
                }
            }
        }
    }

    /// Waits for the last `refresh()`, for tests.
    func waitForRefresh() async {
        await refreshing?.value
    }

    /// Connects the client and records the outcome.
    func connect(_ client: AgentSetup.Client) async {
        guard activity[client] != .connecting else { return }
        activity[client] = .connecting
        let result = await service.connect(client, executableURL: executableURL)
        switch result {
        case .connected:
            activity[client] = nil
            remember(client, Connection(helperPath: helperPath, confirmed: true))
        case .handedOff:
            // Asks for the confirmation until the app quits; after that the row only says a
            // link was sent.
            activity[client] = .handedOff
            remember(client, Connection(helperPath: helperPath, confirmed: false))
        case .failed(let reason):
            activity[client] = .failed(reason)
        }
    }

    /// Closes every agent's connection to the server, ending their calls and withdrawing their
    /// questions. The server keeps listening, and the agents can connect again.
    func disconnectAll() async {
        await server?.disconnectAll()
    }

    private func remember(_ client: AgentSetup.Client, _ connection: Connection) {
        connections[client] = connection
        available[client] = true
        guard let store else { return }
        let encoded = Dictionary(uniqueKeysWithValues: connections.map { ($0.key.rawValue, $0.value) })
        if let data = try? JSONEncoder().encode(encoded) {
            store.set(data, forKey: Preferences.connectedAgentClients)
        }
    }

    private static func load(from store: UserDefaults) -> [AgentSetup.Client: Connection]? {
        guard
            let data = store.data(forKey: Preferences.connectedAgentClients),
            let decoded = try? JSONDecoder().decode([String: Connection].self, from: data)
        else { return nil }
        return Dictionary(uniqueKeysWithValues: decoded.compactMap { key, value in
            AgentSetup.Client(rawValue: key).map { ($0, value) }
        })
    }

    /// The demo's fixed mix: Claude Code connected, Antigravity connected from another copy of
    /// Tether, Cursor sent an install link earlier, Codex ready and VS Code not installed
    /// (`FakeAgentConnectionService.demo()`).
    static func demoConnections(helperPath: String) -> [AgentSetup.Client: Connection] {
        [
            .claudeCode: Connection(helperPath: helperPath, confirmed: true),
            .cursor: Connection(helperPath: helperPath, confirmed: false),
            .antigravity: Connection(helperPath: "/Applications/Tether (Old).app/Contents/MacOS/\(Tether.mcpExecutableName)", confirmed: true),
        ]
    }
}

extension AgentClientsModel.State {
    /// The row's status line.
    func summary(for client: AgentSetup.Client) -> String {
        switch self {
        case .checking: "Checking…"
        case .notFound: "Not found on this Mac"
        case .ready: "Not connected"
        case .connecting: "Connecting…"
        case .connected: "Connected"
        case .handedOff: "Confirm in \(client.displayName)"
        case .sent: "Sent to \(client.displayName)"
        case .otherCopy: "Points to another copy"
        case .failed(let reason): reason
        }
    }

    /// The Connect button's title; nil hides the button.
    var actionTitle: String? {
        switch self {
        case .checking, .notFound, .connecting: nil
        case .ready: "Connect"
        case .connected, .handedOff, .sent, .otherCopy: "Reconnect"
        case .failed: "Try Again"
        }
    }

    enum Tone { case neutral, success, attention, failure }

    var tone: Tone {
        switch self {
        case .checking, .notFound, .ready, .connecting, .sent: .neutral
        case .connected: .success
        case .handedOff, .otherCopy: .attention
        case .failed: .failure
        }
    }
}
