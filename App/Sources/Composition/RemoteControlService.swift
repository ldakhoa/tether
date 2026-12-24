import Foundation
import Synchronization
import TetherCore
import TetherHost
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

    /// The pairing state the Mac may show: a code a fleet hub opened for one of its members is
    /// `openForMember`, without the code.
    var pairingState: RemotePairingState { get }
    /// The pairing state now, then every change.
    func pairingUpdates() -> AsyncStream<RemotePairingState>
    /// Whether a code a fleet hub opened for one of its members opened moments ago and is still
    /// open, so that an opening that leaves it alone would be refused now.
    var memberIsPairing: Bool { get }
    /// Opens pairing with a new code, in place of any code open. Throws while the server is off,
    /// and, unless `replacingMembers`, while a hub member's code opened moments ago is open
    /// (`RemoteServerError.memberIsPairing`), which it leaves as it is.
    @discardableResult
    func beginPairing(minutes: UInt32, replacingMembers: Bool) throws -> RemotePairingState
    /// Closes pairing; the code shown stops working. A code a fleet hub opened for one of its
    /// members stays open: only a code this Mac opened closes.
    func cancelPairing()

    var pairedClients: [PairedClient] { get }
    /// The paired devices now, then every change.
    func pairedClientUpdates() -> AsyncStream<[PairedClient]>
    /// Forgets a paired device and disconnects it.
    func revoke(_ clientID: String) throws

    /// Whether a web browser can reach remote control (`.off` while stopped).
    var browserStatus: BrowserAccessStatus { get }
    /// The browser access status now, then every change.
    func browserStatusUpdates() -> AsyncStream<BrowserAccessStatus>
    /// Opens pairing for a browser on this Mac and returns the code this call opened, with the
    /// page's address carrying it. The page uses the code only when that browser is not paired
    /// yet. Throws while browser access is not running, and while a hub member's code opened
    /// moments ago is open (`RemoteServerError.memberIsPairing`), which it leaves as it is.
    ///
    /// Read the code from what this returns, never from `pairingState` afterwards: a hub member's
    /// request can open another code in between, and that one is not the Mac's to show.
    func beginBrowserPairing(minutes: UInt32) throws -> (pairing: RemotePairingState, url: URL)
    /// Sets the host names the browser page may also be reached under besides `localhost`, as
    /// typed (see `BrowserHostName(parsing:)`). Applies at once, running or not, and is kept for a
    /// server made later. Returns how the entries were read.
    @discardableResult
    func setBrowserAllowedHosts(_ entries: [String]) -> BrowserHostList

    /// Whether other machines on the local network can open the page over HTTPS (`.off` while
    /// it is not allowed or browser access is not running).
    var browserNetworkStatus: BrowserNetworkStatus { get }
    /// The local network status now, then every change.
    func browserNetworkStatusUpdates() -> AsyncStream<BrowserNetworkStatus>
    /// Allows or stops serving the page on the local network. Applies at once, running or not,
    /// and is kept for a server made later.
    func setAllowsBrowserNetwork(_ allowed: Bool)

    /// Allows or stops connections from this Mac's Tailscale tailnet: the iPhone app's, and the
    /// browser page's over HTTPS while browser access runs. Applies at once, running or not, and
    /// is kept for a server made later.
    func setAllowsTailscale(_ allowed: Bool)
    /// This Mac's tailnet addresses and MagicDNS name, read while the server runs (empty while it
    /// is stopped).
    var tailnetNames: TailnetNames { get }
    /// The tailnet names now, then every change.
    func tailnetUpdates() -> AsyncStream<TailnetNames>

    /// Allows or stops a paired browser calling the debugging tools. Applies at once, running or
    /// not, and is kept for a server made later; a call already running finishes.
    func setAllowsBrowserTools(_ allowed: Bool)

    /// Allows or stops a paired browser capturing network traffic, on top of the debugging
    /// tools. Applies at once, running or not, and is kept for a server made later; turning it
    /// off stops the captures browsers started.
    func setAllowsBrowserNetworkCapture(_ allowed: Bool)

    /// Lets a paired browser that asks hear the device it shows, or stops it. Applies at once,
    /// running or not, and is kept for a server made later.
    func setAllowsDeviceSound(_ allowed: Bool)
    func setAllowsBrowserMicrophone(_ allowed: Bool)
    func setAllowsSimulatorNetwork(_ allowed: Bool)

    /// Sets the order paired devices and browsers are sent the device list in. Applies with the
    /// next list sent, and is kept for a server made later.
    func setDeviceOrder(_ order: @escaping RemoteDeviceOrder)
}

/// The app's one `RemoteControlServer`, made on first use so a Mac that never turns remote
/// control on never reads its keys.
final class LiveRemoteControl: RemoteControlService {
    private let make: @Sendable ([String], Bool) throws -> RemoteControlServer
    private let server = Mutex<RemoteControlServer?>(nil)
    /// The extra host names, for the server once it is made.
    private let allowedHosts = Mutex<[String]>([])
    /// Whether the page is served on the local network too, for the server once it is made.
    private let allowsNetwork = Mutex(false)
    private let allowsTailscale = Mutex(false)
    /// Whether a paired browser may call the debugging tools, for the server once it is made.
    private let allowsTools = Mutex(true)
    private let allowsCapture = Mutex(false)
    private let allowsSound = Mutex(DeviceSoundHub.defaultEnabled)
    private let allowsMicrophone = Mutex(false)
    private let allowsSimulatorNetwork = Mutex(false)
    private let deviceOrder = Mutex<RemoteDeviceOrder?>(nil)

    /// - Parameters:
    ///   - store: where the Mac's identity and the paired devices are kept.
    ///   - toolRunner: runs the debugging tools a paired browser calls; nil offers none.
    ///   - agents: the agent server's status and activity, for a paired browser's Agent tab.
    ///   - passcodeAccess: what browsers earned, which ends with their pairing.
    convenience init(
        registry: DeviceRegistry, store: any RemoteSecureStore, toolRunner: (any RemoteToolRunner)? = nil,
        agents: AgentActivityFeed? = nil, sessions: DeviceSessions? = nil, passcodeAccess: SavedPasscodeAccess? = nil
    ) {
        self.init { allowedHosts, allowsNetwork in
            let server = try RemoteControlServer(
                registry: registry, store: store, port: RemoteControlServer.defaultPort, browserPort: RemoteControlServer.defaultBrowserPort,
                browserAllowedHosts: allowedHosts, allowsBrowserNetwork: allowsNetwork, toolRunner: toolRunner, agents: agents,
                deviceSessions: sessions
            )
            passcodeAccess?.follow(server)
            return server
        }
    }

    /// - Parameter make: makes the server on first use, given the extra host names and whether
    ///   the page is served on the local network. Tests pass one that runs a real server on
    ///   ports of their own, with a store in memory and no Bonjour.
    init(make: @escaping @Sendable (_ allowedHosts: [String], _ allowsNetwork: Bool) throws -> RemoteControlServer) {
        self.make = make
    }

    private var current: RemoteControlServer? { server.withLock { $0 } }

    func loaded() throws -> RemoteControlServer {
        try server.withLock { server in
            if let server { return server }
            let made = try make(allowedHosts.withLock { $0 }, allowsNetwork.withLock { $0 })
            made.setAllowsTailscale(allowsTailscale.withLock { $0 })
            made.setAllowsBrowserTools(allowsTools.withLock { $0 })
            made.setAllowsBrowserNetworkCapture(allowsCapture.withLock { $0 })
            made.setAllowsBrowserMicrophone(allowsMicrophone.withLock { $0 })
            made.setAllowsSimulatorNetwork(allowsSimulatorNetwork.withLock { $0 })
            let sound = allowsSound.withLock { $0 }
            if sound != DeviceSoundHub.defaultEnabled { Task { await made.setDeviceSound(sound) } }
            made.setDeviceOrder(deviceOrder.withLock { $0 })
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

    /// Whether a paired device or browser shows the device or works on it now.
    func isUsing(_ id: DeviceID) async -> Bool { await current?.isUsing(id) == true }

    var pairingState: RemotePairingState { current?.pairingState ?? .closed }

    func pairingUpdates() -> AsyncStream<RemotePairingState> {
        current?.pairingUpdates() ?? Self.just(.closed)
    }

    var memberIsPairing: Bool { current?.memberIsPairing ?? false }

    @discardableResult
    func beginPairing(minutes: UInt32, replacingMembers: Bool) throws -> RemotePairingState {
        try loaded().beginPairing(minutes: minutes, when: replacingMembers ? .always : .noMemberIsPairing)
    }

    func cancelPairing() { current?.cancelPairing(keepingMembersCode: true) }

    var pairedClients: [PairedClient] { current?.pairedClients ?? [] }

    func pairedClientUpdates() -> AsyncStream<[PairedClient]> {
        current?.pairedClientUpdates() ?? Self.just([])
    }

    func revoke(_ clientID: String) throws { try loaded().revoke(clientID) }

    var browserStatus: BrowserAccessStatus { current?.browserStatus ?? .off }

    func browserStatusUpdates() -> AsyncStream<BrowserAccessStatus> {
        current?.browserStatusUpdates() ?? Self.just(.off)
    }

    func beginBrowserPairing(minutes: UInt32) throws -> (pairing: RemotePairingState, url: URL) {
        try loaded().beginBrowserPairing(minutes: minutes, when: .noMemberIsPairing)
    }

    @discardableResult
    func setBrowserAllowedHosts(_ entries: [String]) -> BrowserHostList {
        // Under the server's lock, so a server being made now cannot miss the change.
        server.withLock { server in
            allowedHosts.withLock { $0 = entries }
            return server?.setBrowserAllowedHosts(entries) ?? BrowserHostList(parsing: entries)
        }
    }

    var browserNetworkStatus: BrowserNetworkStatus { current?.browserNetworkStatus ?? .off }

    func browserNetworkStatusUpdates() -> AsyncStream<BrowserNetworkStatus> {
        current?.browserNetworkStatusUpdates() ?? Self.just(.off)
    }

    func setAllowsBrowserNetwork(_ allowed: Bool) {
        // Under the server's lock, as for the host names.
        server.withLock { server in
            allowsNetwork.withLock { $0 = allowed }
            server?.setAllowsBrowserNetwork(allowed)
        }
    }

    func setAllowsTailscale(_ allowed: Bool) {
        // Under the server's lock, as for the host names.
        server.withLock { server in
            allowsTailscale.withLock { $0 = allowed }
            server?.setAllowsTailscale(allowed)
        }
    }

    var tailnetNames: TailnetNames { current?.tailnetNames ?? TailnetNames() }

    func tailnetUpdates() -> AsyncStream<TailnetNames> {
        current?.tailnetUpdates() ?? Self.just(TailnetNames())
    }

    func setAllowsBrowserTools(_ allowed: Bool) {
        // Under the server's lock, as for the host names.
        server.withLock { server in
            allowsTools.withLock { $0 = allowed }
            server?.setAllowsBrowserTools(allowed)
        }
    }

    func setAllowsBrowserNetworkCapture(_ allowed: Bool) {
        // Under the server's lock, as for the host names.
        server.withLock { server in
            allowsCapture.withLock { $0 = allowed }
            server?.setAllowsBrowserNetworkCapture(allowed)
        }
    }

    func setAllowsBrowserMicrophone(_ allowed: Bool) {
        server.withLock { server in
            allowsMicrophone.withLock { $0 = allowed }
            server?.setAllowsBrowserMicrophone(allowed)
        }
    }

    func setAllowsSimulatorNetwork(_ allowed: Bool) {
        server.withLock { server in
            allowsSimulatorNetwork.withLock { $0 = allowed }
            server?.setAllowsSimulatorNetwork(allowed)
        }
    }

    func setAllowsDeviceSound(_ allowed: Bool) {
        // Under the server's lock, as for the host names.
        let server = self.server.withLock { server in
            allowsSound.withLock { $0 = allowed }
            return server
        }
        if let server { Task { await server.setDeviceSound(allowed) } }
    }

    func setDeviceOrder(_ order: @escaping RemoteDeviceOrder) {
        // Under the server's lock, as for the host names.
        server.withLock { server in
            deviceOrder.withLock { $0 = order }
            server?.setDeviceOrder(order)
        }
    }

    private static func just<Value: Sendable>(_ value: Value) -> AsyncStream<Value> {
        AsyncStream { continuation in
            continuation.yield(value)
            continuation.finish()
        }
    }
}

/// Remote control for the demo and the tests: no network, no Keychain, no files. It reports what it is
/// told, and pairing hands out a code of its own each time it opens one, `demoCode` first, until
/// `completePairing` pairs a device.
final class FakeRemoteControl: RemoteControlService {
    static let demoPort: UInt16 = 52_731
    static let demoCode = "428913"

    /// The code the fake's `index`th opening hands out, counting from 0: `demoCode` first, and a
    /// different one each time after it, so a test sees which opening a code came from.
    static func code(opening index: Int) -> String {
        index == 0 ? demoCode : String(format: "%06d", (428_913 + index * 271_829) % 1_000_000)
    }
    /// The page browser access serves, on this build's port.
    static var browserPage: URL { URL(string: "http://localhost:\(Tether.identity.remoteBrowserPort)/")! }
    /// How the local network reaches the page in the demo: an invented Mac name and address, and
    /// a made-up certificate fingerprint.
    static var networkAccess: BrowserNetworkAccess {
        networkAccess(local: true, tailnet: nil)
    }

    /// The network page's addresses for the permissions given, noting a replaced certificate
    /// when this fake was made to.
    private func networkAccess(local: Bool, tailnet: TailnetNames?) -> BrowserNetworkAccess {
        var access = Self.networkAccess(local: local, tailnet: tailnet)
        if certificateReplaced { access.replacedFingerprint = String(repeating: "00 ", count: 31) + "00" }
        return access
    }

    /// The demo Mac's invented tailnet: a MagicDNS name under an example tailnet, and an address.
    static let demoTailnet = TailnetNames(addresses: ["100.64.0.4"], magicDNSName: "demo-mac.example-tailnet.ts.net")

    /// The network page's addresses in the demo, for the permissions given.
    static func networkAccess(local: Bool, tailnet: TailnetNames?) -> BrowserNetworkAccess {
        let port = Tether.identity.remoteBrowserSecurePort
        let tailnetHosts = tailnet.map { [$0.magicDNSName].compactMap(\.self) + $0.addresses } ?? []
        return BrowserNetworkAccess(
            port: port,
            pageURLs: local ? [URL(string: "https://demo-mac.local:\(port)/")!, URL(string: "https://192.0.2.4:\(port)/")!] : [],
            tailnetPageURLs: tailnetHosts.compactMap { URL(string: "https://\($0):\(port)/") },
            certificateFingerprint: (0..<32).map { String(format: "%02X", ($0 * 37 + 11) % 256) }.joined(separator: " ")
        )
    }

    private struct State {
        var loaded = false
        var listening = false
        var connected: [String]
        var allowedHosts: [String] = []
        var allowsNetwork = false
        var allowsTailscale = false
        var allowsTools = true
        var allowsCapture = false
        var allowsSound = DeviceSoundHub.defaultEnabled
        var allowsMicrophone = false
        var allowsSimulatorNetwork = false
        var deviceOrder: RemoteDeviceOrder?
        var pairingsOpened = 0
        var lastCodeOpened: String?
        var afterOpening: (@Sendable () -> Void)?
        /// When the member's code the fake holds opened, while it holds one (open or not), and
        /// whether it can still be used.
        var membersCodeOpenedAt: ContinuousClock.Instant?
        var membersCodeIsOpen = false
        var freshPairingCode = RemoteControlServer.freshPairingCode
        /// When this Mac was last refused a code because a member's was fresh, until it opens one.
        var macRefusedAt: ContinuousClock.Instant?
    }

    private let state: Mutex<State>
    private let loadError: String?
    private let startError: String?
    private let browserError: String?
    private let networkError: String?
    /// Whether the network page's certificate replaced an earlier one, as after a rename.
    private let certificateReplaced: Bool
    private let hostName: String
    private let statusBroadcaster = Broadcaster<RemoteServerStatus>(delivery: .everyValue, replaysLatest: true, initial: .stopped)
    private let pairingBroadcaster = Broadcaster<RemotePairingState>(delivery: .everyValue, replaysLatest: true, initial: .closed)
    private let clientsBroadcaster: Broadcaster<[PairedClient]>
    private let browserBroadcaster = Broadcaster<BrowserAccessStatus>(delivery: .everyValue, replaysLatest: true, initial: .off)
    private let networkBroadcaster = Broadcaster<BrowserNetworkStatus>(delivery: .everyValue, replaysLatest: true, initial: .off)
    private let tailnetBroadcaster = Broadcaster<TailnetNames>(delivery: .latestOnly, replaysLatest: true, initial: TailnetNames())
    /// The tailnet the fake Mac is on while it runs.
    private let tailnet: TailnetNames

    /// - Parameters:
    ///   - clients: the devices already paired.
    ///   - connected: the names of the paired devices that connect while the server runs.
    ///   - loadError: makes `load()` fail with this message.
    ///   - startError: makes `start()` fail with this message.
    ///   - browserError: makes browser access fail with this message when `start()` runs, leaving
    ///     the server itself running, as the real one does.
    ///   - networkError: makes serving the page on the local network fail with this message,
    ///     leaving browser access on this Mac running.
    ///   - tailnet: the tailnet the Mac is on while the server runs; none by default.
    ///   - certificateReplaced: the network page reports that its certificate replaced another.
    init(
        clients: [PairedClient] = [],
        connected: [String] = [],
        hostName: String = "Demo Mac",
        loadError: String? = nil,
        startError: String? = nil,
        browserError: String? = nil,
        networkError: String? = nil,
        tailnet: TailnetNames = TailnetNames(),
        certificateReplaced: Bool = false
    ) {
        state = Mutex(State(connected: connected))
        self.tailnet = tailnet
        clientsBroadcaster = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: clients)
        self.hostName = hostName
        self.loadError = loadError
        self.startError = startError
        self.browserError = browserError
        self.networkError = networkError
        self.certificateReplaced = certificateReplaced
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
        return FakeRemoteControl(clients: clients, connected: ["Studio iPad"], tailnet: demoTailnet)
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
        tailnetBroadcaster.send(tailnet)
        browserBroadcaster.send(browserError.map { .failed($0) } ?? .running(pageURL: Self.browserPage))
        updateNetwork()
    }

    /// The network page's status for the switches and browser access now.
    private func updateNetwork() {
        let (local, tailscale) = state.withLock { ($0.allowsNetwork, $0.allowsTailscale) }
        let status: BrowserNetworkStatus = if !(local || tailscale) || !browserStatus.isRunning {
            .off
        } else if let networkError {
            .failed(networkError)
        } else {
            .running(networkAccess(local: local, tailnet: tailscale ? tailnetNames : nil))
        }
        if networkBroadcaster.latest != status { networkBroadcaster.send(status) }
    }

    func stop() {
        let wasListening = state.withLock { state in
            defer { state.listening = false }
            return state.listening
        }
        guard wasListening else { return }
        state.withLock { $0.membersCodeIsOpen = false }
        pairingBroadcaster.send(.closed)
        statusBroadcaster.send(.stopped)
        tailnetBroadcaster.send(TailnetNames())
        browserBroadcaster.send(.off)
        updateNetwork()
    }

    var pairingState: RemotePairingState { pairingBroadcaster.latest ?? .closed }
    func pairingUpdates() -> AsyncStream<RemotePairingState> { pairingBroadcaster.stream() }

    /// How many codes `beginPairing` and `beginBrowserPairing` opened.
    var pairingsOpened: Int { state.withLock { $0.pairingsOpened } }

    /// The code `beginPairing` or `beginBrowserPairing` opened last.
    var lastCodeOpened: String? { state.withLock { $0.lastCodeOpened } }

    /// How long a member's code counts as fresh (`RemoteControlServer.freshPairingCode`),
    /// shortened by tests.
    var freshPairingCode: Duration {
        get { state.withLock { $0.freshPairingCode } }
        set { state.withLock { $0.freshPairingCode = newValue } }
    }

    var memberIsPairing: Bool {
        state.withLock { state in
            guard state.membersCodeIsOpen, let openedAt = state.membersCodeOpenedAt else { return false }
            return ContinuousClock.now - openedAt < state.freshPairingCode
        }
    }

    /// Runs once, after the next code this Mac opens is published and before the call that opened
    /// it returns. Tests open a hub member's code here (`openMemberPairing`), as the hub might at
    /// that very moment.
    var afterOpening: (@Sendable () -> Void)? {
        get { state.withLock { $0.afterOpening } }
        set { state.withLock { $0.afterOpening = newValue } }
    }

    @discardableResult
    func beginPairing(minutes: UInt32, replacingMembers: Bool) throws -> RemotePairingState {
        guard state.withLock({ $0.listening }) else { throw RemoteServerError.notRunning }
        if !replacingMembers, memberIsPairing {
            state.withLock { $0.macRefusedAt = .now }
            throw RemoteServerError.memberIsPairing
        }
        let (code, afterOpening) = state.withLock { state in
            let code = Self.code(opening: state.pairingsOpened)
            state.pairingsOpened += 1
            state.lastCodeOpened = code
            state.membersCodeOpenedAt = nil
            state.membersCodeIsOpen = false
            state.macRefusedAt = nil
            defer { state.afterOpening = nil }
            return (code, state.afterOpening)
        }
        let pairing = Self.openState(code: code, minutes: minutes, hostName: hostName)
        pairingBroadcaster.send(pairing)
        afterOpening?()
        return pairing
    }

    /// Asks for a code for a hub member, as the hub does when a member's browser asks. Refused,
    /// as the server refuses it, while the next code is held for this Mac: within
    /// `freshPairingCode` of a request at this Mac that was refused because a member's code was
    /// fresh (`RemoteServerError.heldForTheMac`). Otherwise opens one as `openMemberPairing` does.
    @discardableResult
    func requestMemberPairing(code: String = "517204") throws -> RemotePairingState {
        if nextCodeIsHeldForTheMac { throw RemoteServerError.heldForTheMac }
        return openMemberPairing(code: code)
    }

    /// Whether the next code is held for this Mac, so that `requestMemberPairing` is refused.
    var nextCodeIsHeldForTheMac: Bool {
        state.withLock { state in
            guard let refused = state.macRefusedAt else { return false }
            return ContinuousClock.now - refused < state.freshPairingCode
        }
    }

    /// Opens a code for a hub member in place of the open one, as a member asking the hub for a
    /// browser pairing would when nothing is held for this Mac (see `requestMemberPairing`), and
    /// returns it with its code, as the hub is given it. The Mac is told only `openForMember`.
    /// Not counted in `pairingsOpened`, which counts this Mac's own codes.
    @discardableResult
    func openMemberPairing(code: String = "517204") -> RemotePairingState {
        state.withLock { state in
            state.membersCodeOpenedAt = .now
            state.membersCodeIsOpen = true
        }
        pairingBroadcaster.send(.openForMember)
        return Self.openState(code: code, minutes: 5, hostName: hostName)
    }

    private static func openState(code: String, minutes: UInt32, hostName: String) -> RemotePairingState {
        let name = hostName.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
        return .open(
            code: code,
            uri: "tether-remote://pair?v=1&host=demo-host&code=\(code)&name=\(name)",
            expiresAt: Date().addingTimeInterval(TimeInterval(minutes) * 60),
            attemptsLeft: 5
        )
    }

    func cancelPairing() {
        guard state.withLock({ $0.membersCodeOpenedAt == nil }) else { return }
        pairingBroadcaster.send(.closed)
    }

    var browserStatus: BrowserAccessStatus { browserBroadcaster.latest ?? .off }
    func browserStatusUpdates() -> AsyncStream<BrowserAccessStatus> { browserBroadcaster.stream() }

    func beginBrowserPairing(minutes: UInt32) throws -> (pairing: RemotePairingState, url: URL) {
        guard browserStatus.isRunning else { throw RemoteServerError.browserAccessOff }
        let pairing = try beginPairing(minutes: minutes, replacingMembers: false)
        guard case .open(let code, _, _, _) = pairing else { throw RemoteServerError.notRunning }
        return (pairing, URL(string: "\(Self.browserPage.absoluteString)#pair=\(code)")!)
    }

    /// The entries last given to `setBrowserAllowedHosts`.
    var browserAllowedHosts: [String] { state.withLock { $0.allowedHosts } }

    @discardableResult
    func setBrowserAllowedHosts(_ entries: [String]) -> BrowserHostList {
        state.withLock { $0.allowedHosts = entries }
        return BrowserHostList(parsing: entries)
    }

    var browserNetworkStatus: BrowserNetworkStatus { networkBroadcaster.latest ?? .off }
    func browserNetworkStatusUpdates() -> AsyncStream<BrowserNetworkStatus> { networkBroadcaster.stream() }

    /// The value last given to `setAllowsBrowserNetwork`.
    var allowsBrowserNetwork: Bool { state.withLock { $0.allowsNetwork } }

    func setAllowsBrowserNetwork(_ allowed: Bool) {
        state.withLock { $0.allowsNetwork = allowed }
        updateNetwork()
    }

    /// The value last given to `setAllowsTailscale`.
    var allowsTailscale: Bool { state.withLock { $0.allowsTailscale } }

    func setAllowsTailscale(_ allowed: Bool) {
        state.withLock { $0.allowsTailscale = allowed }
        updateNetwork()
    }

    var tailnetNames: TailnetNames { tailnetBroadcaster.latest ?? TailnetNames() }
    func tailnetUpdates() -> AsyncStream<TailnetNames> { tailnetBroadcaster.stream() }

    /// The value last given to `setAllowsBrowserTools`.
    var allowsBrowserTools: Bool { state.withLock { $0.allowsTools } }

    func setAllowsBrowserTools(_ allowed: Bool) {
        state.withLock { $0.allowsTools = allowed }
    }

    /// The value last given to `setAllowsDeviceSound`.
    var allowsDeviceSound: Bool { state.withLock { $0.allowsSound } }

    var allowsBrowserMicrophone: Bool { state.withLock { $0.allowsMicrophone } }

    var allowsSimulatorNetwork: Bool { state.withLock { $0.allowsSimulatorNetwork } }

    func setAllowsSimulatorNetwork(_ allowed: Bool) {
        state.withLock { $0.allowsSimulatorNetwork = allowed }
    }

    func setAllowsBrowserMicrophone(_ allowed: Bool) {
        state.withLock { $0.allowsMicrophone = allowed }
    }

    func setAllowsDeviceSound(_ allowed: Bool) {
        state.withLock { $0.allowsSound = allowed }
    }

    /// The value last given to `setAllowsBrowserNetworkCapture`.
    var allowsBrowserNetworkCapture: Bool { state.withLock { $0.allowsCapture } }

    func setAllowsBrowserNetworkCapture(_ allowed: Bool) {
        state.withLock { $0.allowsCapture = allowed }
    }

    /// The order last given to `setDeviceOrder`.
    var deviceOrder: RemoteDeviceOrder? { state.withLock { $0.deviceOrder } }

    func setDeviceOrder(_ order: @escaping RemoteDeviceOrder) {
        state.withLock { $0.deviceOrder = order }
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

    /// Pairs a device with the open code, as an iPhone entering it would, or a browser a hub
    /// member opened the code for when `member` is given.
    @discardableResult
    func completePairing(name: String, id: String = UUID().uuidString, member: FleetMember? = nil) -> PairedClient {
        let client = PairedClient(
            id: id, name: name, publicKey: Data(repeating: 1, count: 32), pairedAt: Date(), member: member
        )
        clientsBroadcaster.send(pairedClients + [client])
        state.withLock { $0.membersCodeIsOpen = false }
        pairingBroadcaster.send(.paired(client))
        return client
    }

    /// Lets the open code run out, as reaching its deadline would. A member's code that ran out
    /// is closed, as the server tells it.
    func expirePairing() {
        let members = state.withLock { state in
            defer { state.membersCodeIsOpen = false }
            return state.membersCodeOpenedAt != nil
        }
        pairingBroadcaster.send(members ? .closed : .expired)
    }
}
