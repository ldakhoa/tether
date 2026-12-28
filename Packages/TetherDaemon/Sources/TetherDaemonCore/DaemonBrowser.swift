import Foundation
import Network
import TetherAgent
import TetherCore
import TetherHost
import TetherRemoteHost

@MainActor
final class DaemonBrowser: AgentBrowserManager {
    struct Access: Sendable {
        let page: URL
        let networkPages: [URL]
        var tailnetPages: [URL] = []
        let fingerprint: String?
        let networkProblem: String?
        var tailnetProblem: String?
    }

    /// Said when Tailscale was asked for and the Mac is on no tailnet.
    nonisolated static let notOnTailnet = "Tailscale is not connected on this Mac"


    /// What a browser is told while capture is off. The page recognizes the option's name.
    nonisolated static let captureTurnedOff =
        "Network capture in the browser is off on this host. Restart it with `tether serve --browser-network-capture` to turn it on."

    nonisolated var managesBrowserClients: Bool { options.sessionPair }
    private let options: DaemonOptions
    private let registry: DeviceRegistry
    private let store: any RemoteSecureStore
    private let recency: DeviceRecency
    private let unlock: BrowserUnlock?
    private let requests: BrowserRequests?
    private let passcodeAccess: SavedPasscodeAccess?
    private let approvals: DaemonApprovals
    private let sessions: DeviceSessions?
    private let settings: DaemonAppControl
    private let jevKeys: JevAPIKeyStore
    private weak var agent: TetherAgentServer?
    private var agents: AgentActivityFeed?
    private var remote: RemoteControlServer?
    private var starting: Task<Void, any Error>?
    private var closed = false
    private var sessionToken: String?
    private var pairingExpiry: (code: String, date: Date)?

    init(
        options: DaemonOptions, registry: DeviceRegistry, state: URL, recency: DeviceRecency,
        approvals: DaemonApprovals, sessions: DeviceSessions?,
        settings: DaemonAppControl, jevKeys: JevAPIKeyStore, unlock: BrowserUnlock? = nil, requests: BrowserRequests? = nil,
        passcodeAccess: SavedPasscodeAccess? = nil
    ) {
        self.passcodeAccess = passcodeAccess
        self.unlock = unlock
        self.requests = requests
        self.settings = settings
        self.jevKeys = jevKeys
        self.options = options
        self.registry = registry
        self.recency = recency
        self.approvals = approvals
        self.sessions = sessions
        if options.fleetAgentsOnly || options.sessionPair {
            // Never restore credentials issued by an earlier run or shared developer host.
            store = MemorySecureStore()
        } else if options.keychain {
            store = KeychainSecureStore(service: RemoteControlServer.keychainService)
        } else {
            let directory = options.stateDirectory != nil || options.demo
                ? state.appending(path: "Remote", directoryHint: .isDirectory)
                : URL.applicationSupportDirectory.appending(path: "Tether/standalone-remote")
            store = FileSecureStore(directory: directory)
        }
    }

    /// - Parameter agents: the server's status and activity, for paired browsers' Agent tab.
    func attach(_ server: TetherAgentServer, agents: AgentActivityFeed? = nil) {
        agent = server
        self.agents = agents
    }

    func stop() async {
        closed = true
        starting?.cancel()
        await remote?.setDeviceSound(false)
        remote?.stop()
        remote = nil
    }

    func start() async throws -> Access {
        try await access(using: host())
    }

    /// The remote control server, made if it was not yet (for joining a fleet hub).
    func remoteServer() throws -> RemoteControlServer {
        try host()
    }

    /// True while a paired browser client is authenticated and connected to this daemon.
    var hasConnectedBrowser: Bool {
        remote?.hasConnectedClients == true
    }

    /// Whether a connected browser shows the device or works on it now.
    func isUsing(_ id: DeviceID) async -> Bool {
        await remote?.isUsing(id) == true
    }

    private func sessionHost() throws -> RemoteControlServer {
        guard options.sessionPair, let remote, !closed else {
            throw DaemonOptionError(message: "No browser session is running. Start tether serve with browser access.")
        }
        return remote
    }

    func connectedBrowsers() throws -> [AgentBrowserClient] {
        try sessionHost().connectedBrowsers.map {
            AgentBrowserClient(id: $0.id, name: $0.name, fingerprint: $0.fingerprint)
        }
    }

    func disconnectBrowsers(id: String?) async throws -> [String] {
        let removed = try await sessionHost().disconnectBrowsers(id: id)
        if id != nil, removed.isEmpty {
            throw DaemonOptionError(message: "Unknown browser ID. Run tether remote clients to see connected browsers.")
        }
        return removed
    }

    func rotateBrowserLink() throws -> URL {
        let host = try sessionHost()
        guard let page = host.browserPageURL else { throw RemoteServerError.browserAccessOff }
        let token = try host.beginBrowserSession()
        sessionToken = token
        return Self.link(page, code: token)
    }

    func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing {
        guard !options.fleetAgentsOnly else {
            throw DaemonOptionError(message: "This Mac is reserved for Fleet automation.")
        }
        let added = BrowserHostList(parsing: request.allowHosts)
        if let bad = added.invalid.first {
            throw DaemonOptionError(message: "\(bad) is not a host name. Use the proxy host without a scheme or path.")
        }
        let host = try host()
        if !added.names.isEmpty {
            host.setBrowserAllowedHosts((host.browserAllowedHosts + added.names).map(\.description))
        }
        if request.network, !host.allowsBrowserNetwork { host.setAllowsBrowserNetwork(true) }
        if request.tailscale, !host.allowsTailscale { host.setAllowsTailscale(true) }
        let access = try await access(using: host)
        try Task.checkCancellation()
        let pairing = try openPairing(on: host)
        return AgentBrowserPairing(
            code: pairing.code, expiresAt: pairing.expires, attemptsLeft: pairing.attempts,
            localLink: Self.link(access.page, code: pairing.code),
            port: try browserPort(access.page),
            networkLinks: access.networkPages.map { Self.link($0, code: pairing.code) },
            tailnetLinks: access.tailnetPages.map { Self.link($0, code: pairing.code) },
            certificateFingerprint: access.fingerprint, networkProblem: access.networkProblem,
            tailnetProblem: access.tailnetProblem,
            allowedHosts: host.browserAllowedHosts.map(\.description), turnedOnRemote: true
        )
    }

    private func host() throws -> RemoteControlServer {
        guard !closed, let agent else { throw CancellationError() }
        if let remote { return remote }
        var controlStatus: AgentToolRunner.ControlStatus?
        if options.hub == nil && settings.offersDeviceControl {
            controlStatus = { [settings] deviceID, checkLock in
                try await settings.controlStatus(deviceID: deviceID, checkLock: checkLock)
            }
        }
        let runner = AgentToolRunner(
            server: agent, isAttended: { [approvals] in await approvals.interactive }, unlock: unlock,
            requests: requests, controlStatus: controlStatus
        )
        // A Fleet pairing must never grant authority over standalone
        // host credentials or the scope of an external choice service.
        let jev: any BrowserJevSettings.Runner = options.androidOnly || options.hub != nil ? runner : BrowserJevSettings(
            runner, keys: jevKeys, read: { [settings] in settings.jevScope },
            write: { [settings] in try settings.setJevEnabled($0) }
        )
        // The run_goal switch, for the person at this host's page only; a Fleet hub's browser
        // does not get it.
        let browserTools: any RemoteToolRunner = options.hub != nil ? jev : BrowserRunGoalSettings(
            jev, refusal: options.demo ? BrowserRunGoalSettings.demoReason : nil,
            read: { [weak agent] in agent?.runGoalEnabled ?? false },
            write: { [weak agent, settings] enabled in
                // Kept first, so a failed write changes nothing.
                try settings.setRunGoal(enabled)
                agent?.setRunGoalEnabled(enabled)
            },
            sources: { [weak agent] in agent?.runGoalSources() ?? [] }
        )
        let host = try RemoteControlServer(
            registry: registry, store: store, advertises: false,
            browserPort: NWEndpoint.Port(rawValue: options.webPort),
            webRoot: options.webRoot ?? options.standaloneWebRoot,
            webAPIOnly: options.webAPIOnly,
            browserAllowedHosts: options.allowedHosts, allowsBrowserNetwork: options.network,
            allowsTailscale: options.tailscale, toolRunner: browserTools, agents: agents,
            deviceSessions: sessions, allowsSimulatorNetwork: ProcessInfo.processInfo.environment["TETHER_SIMULATOR_NETWORK"] == "1",
            deviceSound: options.deviceSound, browserMicrophone: options.browserMicrophone,
            allowsLiveView: options.statement.allowsWatching
        )
        // Off unless asked for: captured traffic shows a paired browser the credentials apps send.
        host.setBrowserNetworkCaptureRefusal(Self.captureTurnedOff)
        passcodeAccess?.follow(host)
        host.setAllowsBrowserNetworkCapture(options.browserNetworkCapture)
        host.setDeviceOrder { [recency] devices in await recency.ordered(devices) }
        remote = host
        return host
    }

    private func access(using host: RemoteControlServer) async throws -> Access {
        // Startup can suspend while Network.framework binds. Concurrent callers share the same
        // startup, including calls that add a proxy host while the page is coming up.
        if let starting {
            try await starting.value
        } else {
            let task = Task { try await host.start() }
            starting = task
            defer { starting = nil }
            try await task.value
        }
        try Task.checkCancellation()
        guard !closed else { throw CancellationError() }
        let page: URL
        switch host.browserStatus {
        case .running(let url): page = url
        case .failed(let message): throw RemoteServerError.listenerFailed(message)
        case .off, .starting: throw RemoteServerError.browserAccessOff
        }

        let local = host.allowsBrowserNetwork
        let tailscale = host.allowsTailscale
        guard local || tailscale else { return Access(page: page, networkPages: [], fingerprint: nil, networkProblem: nil) }
        let deadline = ContinuousClock.now + .seconds(15)
        while true {
            guard !closed else { throw CancellationError() }
            let problem: String
            switch host.browserNetworkStatus {
            case .running(let endpoints):
                // Allowing Tailscale restarts the server: wait for its tailnet addresses unless
                // the Mac is on no tailnet.
                if tailscale, endpoints.tailnetPageURLs.isEmpty, host.tailnetNames.isAvailable, .now < deadline {
                    try await Task.sleep(for: .milliseconds(50))
                    continue
                }
                return Access(
                    page: page, networkPages: endpoints.pageURLs, tailnetPages: endpoints.tailnetPageURLs,
                    fingerprint: endpoints.certificateFingerprint, networkProblem: nil,
                    tailnetProblem: tailscale && endpoints.tailnetPageURLs.isEmpty ? Self.notOnTailnet : nil
                )
            case .failed(let message): problem = message
            case .off, .starting:
                guard .now >= deadline else {
                    try await Task.sleep(for: .milliseconds(50))
                    continue
                }
                problem = "HTTPS did not start in time."
            }
            return Access(
                page: page, networkPages: [], fingerprint: nil,
                networkProblem: local ? problem : nil, tailnetProblem: tailscale ? problem : nil
            )
        }
    }

    private func openPairing(on host: RemoteControlServer) throws -> (code: String, expires: Date?, attempts: Int) {
        if options.sessionPair {
            if sessionToken == nil { sessionToken = try host.beginBrowserSession() }
            let attempts = host.browserSessionAttemptsLeft
            guard let sessionToken, attempts > 0 else {
                throw DaemonOptionError(message: "Too many failed attempts. Run tether remote rotate for a new link.")
            }
            return (sessionToken, nil, attempts)
        }
        if let previous = pairingExpiry, previous.date > .now {
            switch host.pairingState {
            case .open(let code, _, _, let attempts), .coolingDown(let code, _, _, let attempts):
                if code == previous.code { return (code, previous.date, attempts) }
            default: break
            }
        }
        // The code this call opened, not the one open when it is read back: another party may
        // open a code of their own in between. A hub member's code that opened moments ago is
        // left as it is, as the Mac app leaves it, and this call is refused with the same
        // sentence; one that old was given up on and is replaced.
        guard host.browserPageURL != nil else { throw RemoteServerError.browserAccessOff }
        guard case .open(let code, _, let expires, let attempts) = try host.beginPairing(when: .noMemberIsPairing) else {
            throw RemoteServerError.notRunning
        }
        pairingExpiry = (code, expires)
        return (code, expires, attempts)
    }

    private func browserPort(_ url: URL) throws -> UInt16 {
        guard let port = url.port, let value = UInt16(exactly: port), value != 0 else {
            throw RemoteServerError.browserAccessOff
        }
        return value
    }

    private static func link(_ page: URL, code: String) -> URL {
        var components = URLComponents(url: page, resolvingAgainstBaseURL: false)
        components?.fragment = "pair=\(code)"
        return components?.url ?? page
    }

    nonisolated static func reportPairing(_ pairing: AgentBrowserPairing, apiOnly: Bool, output: DaemonOutput) {
        let expiry = pairing.expiresAt?.ISO8601Format()
        let message: String
        if let expiry {
            message = apiOnly
                ? "Browser endpoints at \(pairing.localLink). Use code \(pairing.code) on the separately hosted page before \(expiry)."
                : "Open \(pairing.localLink) to pair. Code \(pairing.code) expires at \(expiry)."
        } else {
            let instruction = apiOnly
                ? "Browser endpoints at \(pairing.localLink). Paste \(pairing.code) on the separately hosted page."
                : "Open \(pairing.localLink) to pair."
            message = "\(instruction) Keep this link private. It works until the server stops or five attempts fail."
        }
        var fields = ["url": pairing.localLink.absoluteString, "code": pairing.code, "port": String(pairing.port)]
        fields["expires_at"] = expiry
        output.emit("pairing", message, fields: fields)
        reportNetwork(pairing.networkLinks, fingerprint: pairing.certificateFingerprint, problem: pairing.networkProblem, output: output)
        reportTailnet(pairing.tailnetLinks, fingerprint: pairing.certificateFingerprint, problem: pairing.tailnetProblem, output: output)
    }

    nonisolated static func reportAccess(_ access: Access, apiOnly: Bool, output: DaemonOutput) {
        let service = apiOnly ? "Browser endpoints" : "Browser UI"
        output.emit("web", "\(service) listening at \(access.page).", fields: ["url": access.page.absoluteString])
        reportNetwork(access.networkPages, fingerprint: access.fingerprint, problem: access.networkProblem, output: output)
        reportTailnet(access.tailnetPages, fingerprint: access.fingerprint, problem: access.tailnetProblem, output: output)
    }

    private nonisolated static func reportNetwork(_ pages: [URL], fingerprint: String?, problem: String?, output: DaemonOutput) {
        if let problem { output.emit("error", "Browser HTTPS: \(problem)") }
        for page in pages {
            let suffix = fingerprint.map { " Certificate SHA-256 fingerprint \($0)." } ?? ""
            var fields = ["url": page.absoluteString]
            fields["certificate_fingerprint"] = fingerprint
            output.emit("network", "Browser HTTPS at \(page).\(suffix)", fields: fields)
        }
    }

    private nonisolated static func reportTailnet(_ pages: [URL], fingerprint: String?, problem: String?, output: DaemonOutput) {
        if let problem { output.emit("error", "Browser HTTPS over Tailscale: \(problem)") }
        for page in pages {
            let suffix = fingerprint.map { " Certificate SHA-256 fingerprint \($0)." } ?? ""
            var fields = ["url": page.absoluteString]
            fields["certificate_fingerprint"] = fingerprint
            output.emit("tailnet", "Browser HTTPS over Tailscale at \(page).\(suffix)", fields: fields)
        }
    }
}
