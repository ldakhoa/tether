import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost

/// The Mac side of remote control as the app uses it: serving the devices to paired iPhones and
/// iPads, pairing new ones and forgetting them. `RemoteControlServer` in the live app, a fake in
/// the demo and under tests.
protocol RemoteControlService: AnyObject, Sendable {
    /// Reads this Mac's identity and the paired devices (from the live app's `SecretStorage`). Call
    /// before anything else; calling it again after it succeeded does nothing.
    func load() throws

    var status: RemoteServerStatus { get }
    /// The status now, then every change.
    func statusUpdates() -> AsyncStream<RemoteServerStatus>
    /// Starts listening on the local network. Does nothing when already running.
    func start() async throws
    /// Stops listening, disconnects every device and closes pairing.
    func stop()

    var pairingState: RemotePairingState { get }
    /// The pairing state now, then every change.
    func pairingUpdates() -> AsyncStream<RemotePairingState>
    /// Opens pairing with a new code. Throws while the server is off.
    @discardableResult
    func beginPairing() throws -> RemotePairingState
    /// Closes pairing; the code shown stops working.
    func cancelPairing()

    var pairedClients: [PairedClient] { get }
    /// The paired devices now, then every change.
    func pairedClientUpdates() -> AsyncStream<[PairedClient]>
    /// Forgets a paired device and disconnects it.
    func revoke(_ clientID: String) throws
}

/// The app's one `RemoteControlServer`, made on first use so a Mac that never turns remote
/// control on never reads its keys.
final class LiveRemoteControl: RemoteControlService {
    private let make: @Sendable () throws -> RemoteControlServer
    private let server = Mutex<RemoteControlServer?>(nil)

    /// - Parameter store: where the Mac's identity and the paired devices are kept.
    init(registry: DeviceRegistry, store: any RemoteSecureStore) {
        make = { try RemoteControlServer(registry: registry, store: store) }
    }

    private var current: RemoteControlServer? { server.withLock { $0 } }

    private func loaded() throws -> RemoteControlServer {
        try server.withLock { server in
            if let server { return server }
            let made = try make()
            server = made
            return made
        }
    }

    func load() throws { _ = try loaded() }

    var status: RemoteServerStatus { current?.status ?? .stopped }

    func statusUpdates() -> AsyncStream<RemoteServerStatus> {
        current?.statusUpdates() ?? Self.just(.stopped)
    }

    func start() async throws { try await loaded().start() }

    func stop() { current?.stop() }

    var pairingState: RemotePairingState { current?.pairingState ?? .closed }

    func pairingUpdates() -> AsyncStream<RemotePairingState> {
        current?.pairingUpdates() ?? Self.just(.closed)
    }

    @discardableResult
    func beginPairing() throws -> RemotePairingState { try loaded().beginPairing() }

    func cancelPairing() { current?.cancelPairing() }

    var pairedClients: [PairedClient] { current?.pairedClients ?? [] }

    func pairedClientUpdates() -> AsyncStream<[PairedClient]> {
        current?.pairedClientUpdates() ?? Self.just([])
    }

    func revoke(_ clientID: String) throws { try loaded().revoke(clientID) }

    private static func just<Value: Sendable>(_ value: Value) -> AsyncStream<Value> {
        AsyncStream { continuation in
            continuation.yield(value)
            continuation.finish()
        }
    }
}

/// Remote control for the demo and the tests: no network, no Keychain, no files. It reports what it is
/// told, and pairing hands out a fixed code until `completePairing` pairs a device.
final class FakeRemoteControl: RemoteControlService {
    static let demoPort: UInt16 = 52_731
    static let demoCode = "428913"

    private struct State {
        var loaded = false
        var listening = false
        var connected: [String]
    }

    private let state: Mutex<State>
    private let loadError: String?
    private let startError: String?
    private let hostName: String
    private let statusBroadcaster = Broadcaster<RemoteServerStatus>(delivery: .everyValue, replaysLatest: true, initial: .stopped)
    private let pairingBroadcaster = Broadcaster<RemotePairingState>(delivery: .everyValue, replaysLatest: true, initial: .closed)
    private let clientsBroadcaster: Broadcaster<[PairedClient]>

    /// - Parameters:
    ///   - clients: the devices already paired.
    ///   - connected: the names of the paired devices that connect while the server runs.
    ///   - loadError: makes `load()` fail with this message.
    ///   - startError: makes `start()` fail with this message.
    init(
        clients: [PairedClient] = [],
        connected: [String] = [],
        hostName: String = "Demo Mac",
        loadError: String? = nil,
        startError: String? = nil
    ) {
        state = Mutex(State(connected: connected))
        clientsBroadcaster = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: clients)
        self.hostName = hostName
        self.loadError = loadError
        self.startError = startError
    }

    /// Two paired devices with invented names, one of them connected while the server runs.
    static func demo(now: Date = Date()) -> FakeRemoteControl {
        let day: TimeInterval = 86_400
        let clients = [
            PairedClient(
                id: "demo-ipad", name: "Studio iPad", publicKey: Data(repeating: 0x2A, count: 32),
                pairedAt: now.addingTimeInterval(-12 * day), lastConnectedAt: now.addingTimeInterval(-3_600)
            ),
            PairedClient(
                id: "demo-iphone", name: "Test iPhone", publicKey: Data(repeating: 0x5C, count: 32),
                pairedAt: now.addingTimeInterval(-2 * day)
            ),
        ]
        return FakeRemoteControl(clients: clients, connected: ["Studio iPad"])
    }

    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    func load() throws {
        if let loadError { throw Failure(message: loadError) }
        state.withLock { $0.loaded = true }
    }

    var status: RemoteServerStatus { statusBroadcaster.latest ?? .stopped }
    func statusUpdates() -> AsyncStream<RemoteServerStatus> { statusBroadcaster.stream() }

    func start() async throws {
        if let startError {
            statusBroadcaster.send(.failed(startError))
            throw RemoteServerError.listenerFailed(startError)
        }
        let connected = state.withLock { state in
            state.listening = true
            return state.connected.sorted()
        }
        statusBroadcaster.send(.running(port: Self.demoPort, connected: connected))
    }

    func stop() {
        let wasListening = state.withLock { state in
            defer { state.listening = false }
            return state.listening
        }
        guard wasListening else { return }
        pairingBroadcaster.send(.closed)
        statusBroadcaster.send(.stopped)
    }

    var pairingState: RemotePairingState { pairingBroadcaster.latest ?? .closed }
    func pairingUpdates() -> AsyncStream<RemotePairingState> { pairingBroadcaster.stream() }

    @discardableResult
    func beginPairing() throws -> RemotePairingState {
        guard state.withLock({ $0.listening }) else { throw RemoteServerError.notRunning }
        let name = hostName.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
        let pairing = RemotePairingState.open(
            code: Self.demoCode,
            uri: "tether-remote://pair?v=1&host=demo-host&code=\(Self.demoCode)&name=\(name)",
            expiresAt: Date().addingTimeInterval(300),
            attemptsLeft: 5
        )
        pairingBroadcaster.send(pairing)
        return pairing
    }

    func cancelPairing() {
        pairingBroadcaster.send(.closed)
    }

    var pairedClients: [PairedClient] { clientsBroadcaster.latest ?? [] }
    func pairedClientUpdates() -> AsyncStream<[PairedClient]> { clientsBroadcaster.stream() }

    func revoke(_ clientID: String) throws {
        let name = pairedClients.first { $0.id == clientID }?.name
        clientsBroadcaster.send(pairedClients.filter { $0.id != clientID })
        let running = state.withLock { state -> [String]? in
            if let name { state.connected.removeAll { $0 == name } }
            return state.listening ? state.connected.sorted() : nil
        }
        if let running { statusBroadcaster.send(.running(port: Self.demoPort, connected: running)) }
    }

    /// Pairs a device with the open code, as an iPhone entering it would.
    @discardableResult
    func completePairing(name: String, id: String = UUID().uuidString) -> PairedClient {
        let client = PairedClient(id: id, name: name, publicKey: Data(repeating: 1, count: 32), pairedAt: Date())
        clientsBroadcaster.send(pairedClients + [client])
        pairingBroadcaster.send(.paired(client))
        return client
    }

    /// Lets the open code run out, as five minutes without a device would.
    func expirePairing() {
        pairingBroadcaster.send(.expired)
    }
}
