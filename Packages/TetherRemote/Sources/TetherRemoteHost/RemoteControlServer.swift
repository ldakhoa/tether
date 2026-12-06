#if os(macOS)
import Foundation
import Network
import Synchronization
import SystemConfiguration
import TetherCore
import TetherRemoteKit

/// Whether the Mac is serving remote clients.
public enum RemoteServerStatus: Sendable, Equatable {
    case stopped
    case starting
    /// Listening on `port`, advertised over Bonjour. `connected` names the paired devices
    /// connected now.
    case running(port: UInt16, connected: [String])
    case failed(String)

    public var isRunning: Bool {
        if case .running = self { true } else { false }
    }
}

/// Where pairing a new device stands. The Mac shows the code (and a QR code of `uri`) while it is
/// `open` or `coolingDown`.
public enum RemotePairingState: Sendable, Equatable {
    case closed
    case open(code: String, uri: String, expiresAt: Date, attemptsLeft: Int)
    /// A wrong code was entered; the next attempt is accepted at `retryAt`.
    case coolingDown(code: String, uri: String, retryAt: Date, attemptsLeft: Int)
    /// The code expired or too many wrong codes were entered. Start again for a new code.
    case expired
    /// A device paired; pairing is closed again.
    case paired(PairedClient)
}

public enum RemoteServerError: Error, LocalizedError, Equatable {
    case notRunning
    case listenerFailed(String)

    public var errorDescription: String? {
        switch self {
        case .notRunning: "Remote control is off. Turn it on first."
        case .listenerFailed(let message): "Remote control could not start: \(message)"
        }
    }
}

/// Serves the devices of a `DeviceRegistry` to paired iPhones and iPads on the local network.
///
/// Off until `start()`. Every connection is encrypted and both ends prove their long-term keys
/// (Noise KK); a new device pairs only while `beginPairing()` shows a code on the Mac, and the code
/// never crosses the network (SPAKE2). See `Core/crates/tether-remote` for the protocol.
public final class RemoteControlServer: Sendable {
    /// The service the running build keeps its Keychain items under (`dev.tether.Tether.remote`
    /// for the release), so a Debug build has its own host identity and pairings.
    public static var keychainService: String { Tether.identity.remoteKeychainService }

    public let hostID: String
    public let hostName: String

    private let registry: DeviceRegistry
    private let credentials: HostCredentials
    private let gate = RemotePairingGate()
    private let requestedPort: NWEndpoint.Port
    private let advertises: Bool
    let log: @Sendable (String) -> Void
    private let queue = DispatchQueue(label: "dev.tether.remote.listener", qos: .userInitiated)
    private let statusBroadcaster: Broadcaster<RemoteServerStatus>
    private let pairingBroadcaster: Broadcaster<RemotePairingState>
    private let clientsBroadcaster: Broadcaster<[PairedClient]>

    /// Connections that have not finished their handshake, at most this many at once.
    static let maxPendingConnections = 8
    static let handshakeTimeout = Duration.seconds(10)

    private struct State {
        var listener: NWListener?
        var status: RemoteServerStatus = .stopped
        var pairing: RemotePairingState = .closed
        var pairingTask: Task<Void, Never>?
        var clients: [PairedClient]
        var sessions: [UUID: HostClientSession] = [:]
        var established: [UUID: String] = [:]
    }

    private let state: Mutex<State>

    /// - Parameters:
    ///   - registry: the devices to serve.
    ///   - store: where the Mac's key and the paired devices are kept; the Keychain by default.
    ///     The app passes files instead in a build signed ad hoc (see `CodeSigningKind`).
    ///   - hostName: the name clients see; the Mac's computer name by default.
    ///   - port: a fixed port, or `.any` (the default) to let the system choose.
    ///   - advertises: whether to announce the Mac over Bonjour. Off for tests that connect by
    ///     address.
    ///   - log: receives a line for each input a client sends and each input the device refused,
    ///     for diagnosing remote control. Ignored by default.
    public init(
        registry: DeviceRegistry,
        store: any RemoteSecureStore = KeychainSecureStore(service: RemoteControlServer.keychainService),
        hostName: String? = nil,
        port: NWEndpoint.Port = .any,
        advertises: Bool = true,
        log: @escaping @Sendable (String) -> Void = { _ in }
    ) throws {
        self.log = log
        self.advertises = advertises
        self.registry = registry
        self.credentials = try HostCredentials(store: store)
        self.hostID = credentials.hostID
        self.hostName = hostName ?? Self.advertisedName(computerName: Self.computerName(), identity: Tether.identity)
        self.requestedPort = port
        let clients = try credentials.loadClients()
        self.state = Mutex(State(clients: clients))
        self.statusBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .stopped)
        self.pairingBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .closed)
        self.clientsBroadcaster = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: clients)
    }

    deinit {
        stop()
    }

    // MARK: Running

    public var status: RemoteServerStatus { state.withLock { $0.status } }

    /// The status now, then every change.
    public func statusUpdates() -> AsyncStream<RemoteServerStatus> { statusBroadcaster.stream() }

    /// Starts listening on the local network and advertising over Bonjour. Returns once the
    /// listener is ready. Does nothing when already running.
    public func start() async throws {
        let listener: NWListener
        do {
            let alreadyStarted = state.withLock { $0.listener != nil }
            if alreadyStarted { return }
            let parameters = RemoteChannel.parameters()
            parameters.acceptLocalOnly = true
            listener = try NWListener(using: parameters, on: requestedPort)
        } catch {
            setStatus(.failed(error.localizedDescription))
            throw RemoteServerError.listenerFailed(error.localizedDescription)
        }
        var txt = NWTXTRecord()
        txt[RemoteService.hostIDKey] = hostID
        txt[RemoteService.versionsKey] = RemoteService.versionsText
        if advertises {
            listener.service = NWListener.Service(name: hostName, type: RemoteService.bonjourType, txtRecord: txt)
        }
        listener.newConnectionHandler = { [weak self] connection in
            self?.accept(connection)
        }
        state.withLock { $0.listener = listener }
        setStatus(.starting)

        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            let once = OnceFlag()
            let resume: @Sendable (Result<Void, any Error>) -> Void = { result in
                if once.claim() { continuation.resume(with: result) }
            }
            listener.stateUpdateHandler = { [weak self] newState in
                guard let self else { return }
                switch newState {
                case .ready:
                    self.updateRunningStatus()
                    resume(.success(()))
                case .failed(let error):
                    self.stop()
                    self.setStatus(.failed(error.localizedDescription))
                    resume(.failure(RemoteServerError.listenerFailed(error.localizedDescription)))
                case .waiting(let error):
                    // No usable network yet: keep waiting, but tell the caller it is up.
                    self.setStatus(.failed(error.localizedDescription))
                    resume(.success(()))
                case .cancelled:
                    resume(.failure(RemoteServerError.notRunning))
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
    }

    /// Stops listening, disconnects every client and closes pairing.
    public func stop() {
        let (listener, sessions, pairingTask) = state.withLock { state in
            defer {
                state.listener = nil
                state.sessions = [:]
                state.established = [:]
                state.pairingTask = nil
            }
            return (state.listener, Array(state.sessions.values), state.pairingTask)
        }
        guard listener != nil || !sessions.isEmpty else { return }
        listener?.stateUpdateHandler = nil
        listener?.cancel()
        pairingTask?.cancel()
        gate.close()
        setPairing(.closed)
        for session in sessions {
            Task { await session.close(reason: .serverStopping) }
        }
        setStatus(.stopped)
    }

    // MARK: Pairing

    public var pairingState: RemotePairingState { state.withLock { $0.pairing } }

    /// The pairing state now, then every change.
    public func pairingUpdates() -> AsyncStream<RemotePairingState> { pairingBroadcaster.stream() }

    /// Opens pairing with a new code for five minutes. Show the code, or a QR code of the `uri`, on
    /// the Mac; the device enters it.
    @discardableResult
    public func beginPairing() throws -> RemotePairingState {
        guard status.isRunning || status == .starting else { throw RemoteServerError.notRunning }
        let offer = gate.open()
        let pairing = Self.pairingState(gate.status(), hostID: hostID, hostName: hostName) ?? .closed
        _ = offer
        setPairing(pairing)
        let task = Task { [weak self] in
            var spentPolls = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                guard let self, !Task.isCancelled else { return }
                if !self.pollPairing(spentPolls: &spentPolls) { return }
            }
        }
        let previous = state.withLock { state in
            defer { state.pairingTask = task }
            return state.pairingTask
        }
        previous?.cancel()
        return pairing
    }

    /// Closes pairing; the code shown stops working.
    public func cancelPairing() {
        let task = state.withLock { state in
            defer { state.pairingTask = nil }
            return state.pairingTask
        }
        task?.cancel()
        gate.close()
        setPairing(.closed)
    }

    /// Updates the pairing state from the gate. Returns false once pairing has ended.
    private func pollPairing(spentPolls: inout Int) -> Bool {
        let current = state.withLock { $0.pairing }
        switch current {
        case .closed, .expired, .paired: return false
        case .open, .coolingDown: break
        }
        guard let next = Self.pairingState(gate.status(), hostID: hostID, hostName: hostName) else { return false }
        if next == .expired {
            // A successful pairing spends the code too, and reports itself a moment later. Only a
            // code still spent without a pairing after that expired or ran out of attempts.
            spentPolls += 1
            guard spentPolls >= 3 else { return true }
            let stillOpen = state.withLock { state -> Bool in
                if case .open = state.pairing { return true }
                if case .coolingDown = state.pairing { return true }
                return false
            }
            if stillOpen { setPairing(.expired) }
            return false
        }
        if next != current { setPairing(next) }
        return true
    }

    static func pairingState(_ status: PairingStatus, hostID: String, hostName: String) -> RemotePairingState? {
        let now = Date()
        func uri(_ code: String) -> String {
            remotePairingUri(link: PairingLink(hostId: hostID, hostName: hostName, code: code))
        }
        switch status {
        case .closed:
            return nil
        case .open(let code, let expiresIn, let attemptsLeft):
            return .open(code: code, uri: uri(code), expiresAt: now.addingTimeInterval(expiresIn).rounded, attemptsLeft: Int(attemptsLeft))
        case .coolingDown(let code, let retryIn, let attemptsLeft):
            return .coolingDown(code: code, uri: uri(code), retryAt: now.addingTimeInterval(retryIn).rounded, attemptsLeft: Int(attemptsLeft))
        case .spent:
            return .expired
        }
    }

    // MARK: Paired devices

    public var pairedClients: [PairedClient] { state.withLock { $0.clients } }

    /// The paired devices now, then every change.
    public func pairedClientUpdates() -> AsyncStream<[PairedClient]> { clientsBroadcaster.stream() }

    /// Forgets a paired device and disconnects it. It must pair again to connect.
    public func revoke(_ clientID: String) throws {
        let (clients, sessions) = state.withLock { state -> ([PairedClient], [HostClientSession]) in
            state.clients.removeAll { $0.id == clientID }
            let ids = state.established.filter { $0.value == clientID }.map(\.key)
            return (state.clients, ids.compactMap { state.sessions[$0] })
        }
        try credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        for session in sessions {
            Task { await session.close(reason: .revoked) }
        }
    }

    // MARK: Connections

    private func accept(_ connection: NWConnection) {
        // acceptLocalOnly already refuses routed peers; this is a second check on the address.
        let channel = RemoteChannel(connection: connection, label: "dev.tether.remote.client")
        guard let address = channel.remoteAddress, remoteIsLocalNetworkAddress(address: address) else {
            connection.cancel()
            return
        }
        let trusted = state.withLock { $0.clients.map(\.trusted) }
        let config = HostConfig(hostId: hostID, hostName: hostName, identity: credentials.identity, versions: remoteProtocolVersions())
        guard let hostConnection = try? RemoteHostConnection(config: config, trusted: trusted, gate: gate) else {
            connection.cancel()
            return
        }
        let session = HostClientSession(link: HostLink(channel: channel, connection: hostConnection), registry: registry, server: self)
        let admitted = state.withLock { state -> Bool in
            guard state.listener != nil else { return false }
            let pending = state.sessions.count - state.established.count
            guard pending < Self.maxPendingConnections else { return false }
            state.sessions[session.id] = session
            return true
        }
        guard admitted else {
            connection.cancel()
            return
        }
        Task {
            do {
                try await channel.start(timeout: Self.handshakeTimeout)
            } catch {
                self.sessionEnded(session)
                return
            }
            await session.run(handshakeTimeout: Self.handshakeTimeout)
        }
    }

    func clientPaired(_ client: TrustedClient) {
        let paired = PairedClient(id: client.clientId, name: client.clientName, publicKey: client.publicKey, pairedAt: Date())
        let clients = state.withLock { state in
            state.clients.removeAll { $0.id == paired.id }
            state.clients.append(paired)
            return state.clients
        }
        try? credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        let task = state.withLock { state in
            defer { state.pairingTask = nil }
            return state.pairingTask
        }
        task?.cancel()
        setPairing(.paired(paired))
    }

    func sessionEstablished(_ session: HostClientSession, clientID: String) {
        let clients = state.withLock { state -> [PairedClient]? in
            guard state.sessions[session.id] != nil else { return nil }
            state.established[session.id] = clientID
            guard let index = state.clients.firstIndex(where: { $0.id == clientID }) else { return nil }
            state.clients[index].lastConnectedAt = Date()
            return state.clients
        }
        if let clients {
            try? credentials.saveClients(clients)
            clientsBroadcaster.send(clients)
        }
        updateRunningStatus()
    }

    func sessionEnded(_ session: HostClientSession) {
        let removed = state.withLock { state in
            state.established[session.id] = nil
            return state.sessions.removeValue(forKey: session.id) != nil
        }
        if removed { updateRunningStatus() }
    }

    // MARK: Status

    private func updateRunningStatus() {
        let status = state.withLock { state -> RemoteServerStatus? in
            guard let listener = state.listener, let port = listener.port?.rawValue else { return nil }
            let names = state.established.values.compactMap { id in state.clients.first { $0.id == id }?.name }.sorted()
            return .running(port: port, connected: names)
        }
        if let status { setStatus(status) }
    }

    private func setStatus(_ status: RemoteServerStatus) {
        let changed = state.withLock { state in
            defer { state.status = status }
            return state.status != status
        }
        if changed { statusBroadcaster.send(status) }
    }

    private func setPairing(_ pairing: RemotePairingState) {
        let changed = state.withLock { state in
            defer { state.pairing = pairing }
            return state.pairing != pairing
        }
        if changed { pairingBroadcaster.send(pairing) }
    }

    /// The name clients see by default: the Mac's name for the release, with the build after it
    /// otherwise ("Pat's Mac (Debug)"), so a person can tell the two apart on the iPhone.
    public static func advertisedName(computerName: String, identity: TetherIdentity) -> String {
        guard let variant = identity.variant else { return computerName }
        return "\(computerName) (\(variant.capitalized))"
    }

    private static func computerName() -> String {
        if let name = SCDynamicStoreCopyComputerName(nil, nil) as String?, !name.isEmpty { return name }
        return Host.current().localizedName ?? "Mac"
    }
}

private final class OnceFlag: Sendable {
    private let done = Mutex(false)

    /// True the first time only.
    func claim() -> Bool {
        done.withLock { done in
            defer { done = true }
            return !done
        }
    }
}

private extension Date {
    /// Whole seconds, so states polled a moment apart compare equal.
    var rounded: Date { Date(timeIntervalSinceReferenceDate: timeIntervalSinceReferenceDate.rounded()) }
}
#endif
