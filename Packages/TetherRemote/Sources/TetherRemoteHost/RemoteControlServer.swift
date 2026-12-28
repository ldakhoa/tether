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
/// `open` or `coolingDown`. A code a fleet hub opened for one of its members is never told: it is
/// `openForMember` while it lasts, and anyone at the Mac who reads this state learns that a member
/// is pairing, not their code.
public enum RemotePairingState: Sendable, Equatable {
    case closed
    case open(code: String, uri: String, expiresAt: Date, attemptsLeft: Int)
    /// A wrong code was entered; the next attempt is accepted at `retryAt`.
    case coolingDown(code: String, uri: String, retryAt: Date, attemptsLeft: Int)
    /// A fleet hub opened a code for one of its members, for their browser alone. It is closed
    /// once it has paired them (`paired`), was closed or ran out.
    case openForMember
    /// The code expired or too many wrong codes were entered. Start again for a new code.
    case expired
    /// A device paired; pairing is closed again.
    case paired(PairedClient)
}

public enum RemoteServerError: Error, LocalizedError, Equatable {
    case notRunning
    case listenerFailed(String)
    /// Browser access was not asked for, or is not running (see `BrowserAccessStatus`).
    case browserAccessOff
    /// A code a fleet hub opened for one of its members is fresh, and the opening was asked to
    /// leave it as it is (`PairingCondition.noMemberIsPairing`).
    case memberIsPairing
    /// Another code opened since the opening asked for was looked at
    /// (`PairingCondition.nothingOpenedSince`).
    case pairingChanged
    /// A code for a fleet member was asked for while the next code is held for someone at the
    /// Mac, who was refused one moments ago because a member's was fresh (see
    /// `RemoteControlServer.beginPairing`).
    case heldForTheMac

    public var errorDescription: String? {
        switch self {
        case .notRunning: "Remote control is off. Turn it on first."
        case .listenerFailed(let message): "Remote control could not start: \(message)"
        case .browserAccessOff: "Remote control in a web browser is not running."
        case .memberIsPairing:
            "A hub member is pairing a browser with this Mac, so no code was opened and theirs was left as it is; ask again in a few seconds."
        case .pairingChanged: "Another pairing code opened meanwhile."
        case .heldForTheMac:
            "Someone at this Mac asked for a pairing code first, so none was opened for a hub member; ask again in a few seconds."
        }
    }
}

/// When an opening may replace the code that is open (see `RemoteControlServer.beginPairing`).
/// The server decides under the lock every opening takes, so nothing opens in between.
public enum PairingCondition: Sendable, Equatable {
    /// Always: someone at the Mac asked for a new code, whatever is open.
    case always
    /// Unless a code a fleet hub opened for one of its members opened less than
    /// `RemoteControlServer.freshPairingCode` ago and is still open: their browser is probably
    /// using it, so it stays, and the opening throws `RemoteServerError.memberIsPairing`. Every
    /// request at the Mac but the person's own on the pairing sheet asks this. A member's code
    /// older than that was given up on and is replaced. A request at the Mac refused this way
    /// holds the next code for the Mac, so that members who keep asking cannot keep it out.
    case noMemberIsPairing
    /// Only if the gate is still at the opening `generation` names (`PairingOpening.generation`):
    /// a code opened since makes the opening throw `RemoteServerError.pairingChanged`. A hub's
    /// request asks this, with the opening it found no longer fresh.
    case nothingOpenedSince(UInt64)
}

/// How the pairing gate stands, without its code: which opening it is at, whether that opening's
/// code can still be used and since when, and whom it was opened for.
public struct PairingOpening: Sendable, Equatable {
    /// Changes with every code or browser link opened, not when one closes.
    public let generation: UInt64
    /// When the code opened, while it can still be used or has just paired somebody the server
    /// has not recorded yet; nil once their pairing is recorded, once the code was closed or ran
    /// out, and for a browser link, which has no deadline.
    public let openedAt: ContinuousClock.Instant?
    /// Whether a fleet hub opened it for one of its members.
    public let isForMember: Bool

    /// Whether the code can still be used and opened less than `fresh` ago.
    public func isFresh(within fresh: Duration, now: ContinuousClock.Instant = .now) -> Bool {
        openedAt.map { now - $0 < fresh } ?? false
    }
}

/// Puts the devices in the order a client is sent them. It gets the registry's whole list and
/// returns the same devices, reordered.
public typealias RemoteDeviceOrder = @Sendable ([DeviceDescriptor]) async -> [DeviceDescriptor]

/// Serves the devices of a `DeviceRegistry` to paired iPhones and iPads on the local network.
///
/// Off until `start()`. Every connection is encrypted and both ends prove their long-term keys
/// (Noise KK); a new device pairs only while `beginPairing()` shows a code on the Mac, and the code
/// never crosses the network (SPAKE2). See `Core/crates/tether-remote` for the protocol.
///
/// Made with a `browserPort`, it also serves a web browser: a page at
/// `http://localhost:<browserPort>/` (the web client, from `webRoot`) and, on the same port at
/// `/ws`, a WebSocket that carries the same protocol bytes in binary messages. Both listen on the
/// loopback interface only. Another machine reaches them through something the person runs on
/// this Mac and that forwards one port: an SSH forward (the page is then `localhost:<any port>` on
/// that machine), or an HTTPS reverse proxy under its own name, which must be listed in
/// `browserAllowedHosts`. A browser pairs and authenticates exactly like an iPhone; how it
/// reached the Mac earns it nothing. `browserStatus` reports how browser access stands, apart from
/// `status`.
///
/// With `setAllowsBrowserNetwork(true)` (or `allowsBrowserNetwork` at init), browser access also
/// serves the same page over HTTPS on every interface at `browserNetworkPort`, with a certificate
/// the server makes for itself and keeps in `store`, so other machines on the local network open
/// `https://<name>.local:<port>/` directly. `browserNetworkStatus` reports it, with the
/// certificate's fingerprint for the person to compare with the browser's warning page.
///
/// With `setAllowsTailscale(true)` (or `allowsTailscale` at init), a separate permission, machines
/// on the same Tailscale tailnet may connect too: iPhones and iPads to the listener they use, and
/// browsers to the HTTPS page server, which then also runs when only Tailscale is allowed and
/// answers under the Mac's MagicDNS name (`tailnetNames`). See `NetworkReach` for who is admitted.
///
/// Made with a `toolRunner`, it also lets paired browsers call the debugging tools the runner
/// lists (protocol version 2), while `allowsBrowserTools` is on. iPhones and iPads are offered
/// none.
public final class RemoteControlServer: Sendable {
    /// The service the running build keeps its Keychain items under (`dev.tether.Tether.remote`
    /// for the release), so a Debug build has its own host identity and pairings.
    public static var keychainService: String { Tether.identity.remoteKeychainService }

    /// The running build's port for the browser page (`TetherIdentity.remoteBrowserPort`).
    public static var defaultBrowserPort: NWEndpoint.Port {
        NWEndpoint.Port(rawValue: Tether.identity.remoteBrowserPort)!
    }

    /// The running build's HTTPS port for the page on the local network
    /// (`TetherIdentity.remoteBrowserSecurePort`).
    public static var defaultBrowserNetworkPort: NWEndpoint.Port {
        NWEndpoint.Port(rawValue: Tether.identity.remoteBrowserSecurePort)!
    }

    /// The running build's port for the listener iPhones and iPads use
    /// (`TetherIdentity.remoteCompanionPort`). Fixed, so an address a device kept still works after
    /// the Mac restarts; when another program has it, the system chooses one.
    public static var defaultPort: NWEndpoint.Port {
        NWEndpoint.Port(rawValue: Tether.identity.remoteCompanionPort)!
    }

    /// How often, while the page is served on the network, the Mac's names and addresses are read
    /// again: a new name means a new certificate, a new address a new page URL. Tailnet names are
    /// read as often while the server runs.
    static let networkRefreshInterval: Duration = .seconds(10)

    /// The web client's files as built into this package, or nil if they are missing.
    public static var bundledWebRoot: URL? {
        // SwiftPM's Bundle.module traps if the standalone distribution omits the resource bundle.
        var directories = [
            Bundle.main.resourceURL,
            Bundle(for: WebBundleMarker.self).resourceURL,
            Bundle.main.bundleURL,
        ]
        #if DEBUG
        let environment = ProcessInfo.processInfo.environment
        if let path = environment["PACKAGE_RESOURCE_BUNDLE_PATH"] ?? environment["PACKAGE_RESOURCE_BUNDLE_URL"] {
            directories.insert(URL(filePath: path), at: 0)
        }
        // Xcode 26's SwiftPM sets neither and leaves the resources beside the test bundle.
        directories.append(Bundle(for: WebBundleMarker.self).bundleURL.deletingLastPathComponent())
        #endif
        for case let directory? in directories {
            let bundle = Bundle(url: directory.appending(path: "TetherRemote_TetherRemoteHost.bundle"))
            if let root = bundle?.url(forResource: "Web", withExtension: nil),
               FileManager.default.fileExists(atPath: root.appending(path: "index.html").path) {
                return root
            }
        }
        return nil
    }

    private class WebBundleMarker {}

    public let hostID: String
    public let hostName: String

    private let registry: DeviceRegistry
    private let credentials: HostCredentials
    private let gate = RemotePairingGate()
    private let requestedPort: NWEndpoint.Port
    private let advertises: Bool
    private let requestedBrowserPort: NWEndpoint.Port?
    private let webRoot: URL?
    private let webAPIOnly: Bool
    private let browserHosts: BrowserHostPolicy
    private let requestedNetworkPort: NWEndpoint.Port
    private let certificates: BrowserCertificateStore
    private let localHostName: @Sendable () -> String?
    private let tailnetResolver: Mutex<TailnetNameResolver>
    private let toolRunner: (any RemoteToolRunner)?
    /// The host's MCP server as paired browsers see it; nil sends none.
    let agentFeed: AgentActivityFeed?
    /// Whether clients may open a live view of a device.
    let allowsLiveView: Bool
    /// One person per device; nil lets every paired client use every device.
    public let deviceSessions: DeviceSessions?
    /// The device sound sent to clients that ask (protocol version 11); off unless switched on.
    public let deviceSound: DeviceSoundHub
    let microphones: BrowserMicrophones
    let browserVideo: BrowserVideoSettings
    private let networkController = BrowserSimulatorNetwork()
    private let soundTasks: [Task<Void, Never>]
    private let soundStop = Mutex<Task<Void, Never>?>(nil)
    private let browserCapture = BrowserNetworkCapture()
    /// The calls still running after the connection that sent them closed, with the browser's
    /// client id.
    private let outlived = Mutex<[UUID: String]>([:])
    private let onUnpaired = Mutex<(@Sendable (Set<String>) -> Void)?>(nil)
    /// Movies browsers recorded, and the files offered to browser connections to download.
    let browserDownloads = BrowserDownloads()
    /// Where apps uploaded by browsers are kept until they are installed.
    let uploadFolders = BrowserUploadFolders()
    private let browserRecordings: BrowserRecordings
    let log: @Sendable (String) -> Void
    /// Whether each running stream also sends `log` a line of statistics once a second.
    let logsStreamStatistics: Bool
    /// With the statistics, logs `HostLiveCounts` each second they changed.
    /// How many of its streaming objects exist; logged with the stream statistics.
    let liveCounts: HostLiveCounts
    private let liveCountsTask: Task<Void, Never>?
    private let queue = DispatchQueue(label: "dev.tether.remote.listener", qos: .userInitiated)
    private let statusBroadcaster: Broadcaster<RemoteServerStatus>
    private let pairingBroadcaster: Broadcaster<RemotePairingState>
    private let clientsBroadcaster: Broadcaster<[PairedClient]>
    private let browserBroadcaster: Broadcaster<BrowserAccessStatus>
    private let networkBroadcaster: Broadcaster<BrowserNetworkStatus>
    private let tailnetBroadcaster: Broadcaster<TailnetNames>

    /// Connections that have not finished their handshake, at most this many at once. Devices
    /// and browser pages are counted apart, so that neither kind can keep the other out.
    static let maxPendingConnections = 8
    /// The most of those one address other than this Mac's may hold, so that a single machine on
    /// the network cannot keep every other device out by connecting and sending nothing. A device
    /// that reconnects has one, or two while the one before it runs out.
    static let maxPendingConnectionsPerAddress = 2
    static let handshakeTimeout = Duration.seconds(10)
    /// How long a browser page may send nothing before its session is closed. A running page
    /// pings every second, and even a background tab's throttled timers fire well within this.
    static let browserSilenceLimit = Duration.seconds(120)

    private struct State {
        var listener: NWListener?
        /// Whether `listener` was made to accept local peers only.
        var listenerAcceptsLocalOnly = true
        /// The addresses the pairing link offers while pairing is open.
        var pairingAddresses: [PairingAddress] = []
        /// Whether machines on a Tailscale tailnet may connect.
        var tailscaleAllowed: Bool
        var tailnet = TailnetNames()
        var tailnetMonitor: Task<Void, Never>?
        var status: RemoteServerStatus = .stopped
        var pairing: RemotePairingState = .closed
        var pairingTask: Task<Void, Never>?
        var clients: [PairedClient]
        var browserClientIDs: Set<String> = []
        var sessions: [UUID: HostClientSession] = [:]
        /// The address each session connected from.
        var addresses: [UUID: String] = [:]
        /// The sessions of devices that connected from the tailnet.
        var tailnetSessions: Set<UUID> = []
        var established: [UUID: String] = [:]
        var browserStatus: BrowserAccessStatus = .off
        var browserSilenceLimit = RemoteControlServer.browserSilenceLimit
        /// Set while browser access is starting or running; a start that finds it changed was
        /// overtaken by `stop()`.
        var browserToken: UUID?
        var webServer: WebClientServer?
        var webSocketListener: NWListener?
        /// What the page server relays WebSocket upgrades to, while the listener runs.
        var webSocketUpstream: WebSocketUpstream?
        /// Whether the page is to be served on the local network too, when browser access runs.
        var networkAllowed: Bool
        var networkStatus: BrowserNetworkStatus = .off
        /// Set while network access is starting or running; a step that finds it changed was
        /// overtaken by a stop.
        var networkToken: UUID?
        var networkServer: WebClientServer?
        var networkCertificate: BrowserCertificate?
        /// The fingerprint of the certificate a new one replaced while this server ran.
        var networkReplacedFingerprint: String?
        var networkRefresh: Task<Void, Never>?
        /// Whether paired browsers may call the tool runner's tools.
        var toolsAllowed: Bool
        var replayAccess = SessionAccessGrant()
        var simulatorAccess: SessionAccessGrant?
        var deviceOrder: RemoteDeviceOrder?
        /// The last removal of the upload folders earlier hosts left behind.
        var uploadSweep: Task<Void, Never>?
        /// The codes opened lately, oldest first, and who each was opened for. A client that
        /// pairs is recorded for exactly that party, found by its code's generation, or not at
        /// all once the code is no longer listed.
        var openedCodes: [OpenedCode] = []
        var freshPairingCode = RemoteControlServer.freshPairingCode
        /// When a request at the Mac was last refused a code because a member's was fresh, until
        /// someone at the Mac opens one. For `freshPairingCode` after it, the next code is held
        /// for the Mac: no code opens for a member.
        var macRefusedAt: ContinuousClock.Instant?
        /// How many times an open code's state was read from the gate.
        var pairingPolls = 0
        var beforeRecordingPairing: (@Sendable () async -> Void)?
        var beforeOpeningPairing: (@Sendable () -> Void)?
        var afterOpeningPairing: (@Sendable () -> Void)?
        var afterStoppingPairing: (@Sendable () -> Void)?
        var beforeEstablishing: (@Sendable () -> Void)?
    }

    /// A code the pairing gate opened: the gate's generation for it, the fleet member a hub
    /// asked for it, or nil for someone at the Mac, and when it opened (nil for a browser link,
    /// which has no deadline).
    private struct OpenedCode {
        let generation: UInt64
        let member: FleetMember?
        let openedAt: ContinuousClock.Instant?
    }

    /// How long a code counts as being entered after it opens: a member's browser uses the code
    /// it is given within seconds, and a person types one in about as long. A request at the Mac
    /// that may not replace a member's code (`PairingCondition.noMemberIsPairing`) is refused
    /// while it is this fresh, and the fleet hub link waits this long for any code before it
    /// replaces it with one for another member. A request at the Mac that was refused holds the
    /// next code for the Mac for as long.
    public static let freshPairingCode: Duration = .seconds(20)

    /// How many opened codes are remembered. A client reports the code it paired with as soon as
    /// its handshake ends, so only a code replaced a moment before is ever looked up.
    private static let rememberedCodes = 8

    private let state: Mutex<State>

    /// Runs before a client that has just paired is recorded. Tests hold a pairing here, between
    /// the gate spending its code and the server recording it.
    var beforeRecordingPairing: (@Sendable () async -> Void)? {
        get { state.withLock { $0.beforeRecordingPairing } }
        set { state.withLock { $0.beforeRecordingPairing = newValue } }
    }

    /// Runs once, as the next `beginPairing` is about to take the state lock to open its code.
    /// Tests stop the server here, as another caller might at that very moment. Nil (the
    /// default) runs nothing.
    var beforeOpeningPairing: (@Sendable () -> Void)? {
        get { state.withLock { $0.beforeOpeningPairing } }
        set { state.withLock { $0.beforeOpeningPairing = newValue } }
    }

    /// Runs once, after the next `beginPairing` has opened and published its code and let go of
    /// the state lock. Tests open or close another code here, as another party might at that very
    /// moment. Nil (the default) runs nothing.
    var afterOpeningPairing: (@Sendable () -> Void)? {
        get { state.withLock { $0.afterOpeningPairing } }
        set { state.withLock { $0.afterOpeningPairing = newValue } }
    }

    /// Runs once, in the next `stop()`, as soon as it has closed and published the open code and
    /// let go of the state lock, before the rest of the server stops. Tests ask for a code here,
    /// as another caller might at that very moment. Nil (the default) runs nothing.
    var afterStoppingPairing: (@Sendable () -> Void)? {
        get { state.withLock { $0.afterStoppingPairing } }
        set { state.withLock { $0.afterStoppingPairing = newValue } }
    }

    /// `freshPairingCode`, shortened by tests.
    var freshPairingCode: Duration {
        get { state.withLock { $0.freshPairingCode } }
        set { state.withLock { $0.freshPairingCode = newValue } }
    }

    /// How many times an open code's state was read from the gate, for tests that wait for a
    /// poll to have happened.
    var pairingPolls: Int { state.withLock { $0.pairingPolls } }

    /// Runs when a client's handshake has ended, before its session is recorded, on the session
    /// and without letting anything else run there. Tests stop the server here.
    var beforeEstablishing: (@Sendable () -> Void)? {
        get { state.withLock { $0.beforeEstablishing } }
        set { state.withLock { $0.beforeEstablishing = newValue } }
    }

    /// `browserSilenceLimit`, shortened by tests.
    var browserSilenceLimit: Duration {
        get { state.withLock { $0.browserSilenceLimit } }
        set { state.withLock { $0.browserSilenceLimit = newValue } }
    }

    /// - Parameters:
    ///   - registry: the devices to serve.
    ///   - store: where the Mac's key and the paired devices are kept; the Keychain by default.
    ///     The app passes files instead in a build signed ad hoc (see `CodeSigningKind`).
    ///   - hostName: the name clients see; the Mac's computer name by default.
    ///   - port: a fixed port, usually `defaultPort`, or `.any` (the default) to let the system
    ///     choose. A fixed port another program has gives way to one the system chooses.
    ///   - advertises: whether to announce the Mac over Bonjour. Off for tests that connect by
    ///     address.
    ///   - browserPort: the loopback port to serve the web client on, usually
    ///     `defaultBrowserPort`; `.any` lets the system choose. Nil (the default) serves no browser.
    ///   - webRoot: the web client's folder; `bundledWebRoot` by default.
    ///   - webAPIOnly: serve the configuration and WebSocket for a page hosted elsewhere.
    ///   - browserAllowedHosts: host names the page may also be reached under, as a person types
    ///     them (see `BrowserHostName(parsing:)`); entries that are not names are ignored. Change
    ///     them later with `setBrowserAllowedHosts(_:)`.
    ///   - allowsBrowserNetwork: whether browser access also serves the page over HTTPS to the
    ///     local network; off by default. Change it later with `setAllowsBrowserNetwork(_:)`.
    ///   - browserNetworkPort: the HTTPS port for that, usually `defaultBrowserNetworkPort`;
    ///     `.any` lets the system choose.
    ///   - allowsTailscale: whether machines on the Mac's Tailscale tailnet may connect, iPhones
    ///     and browsers alike; off by default. Change it later with `setAllowsTailscale(_:)`.
    ///   - localHostName: reads the Mac's `.local` name, which the certificate and the page's
    ///     address use; `LocalNetworkNames.systemLocalHostName` by default. For tests.
    ///   - toolRunner: runs the debugging tools paired browsers may call. Nil (the default)
    ///     offers none.
    ///   - allowsBrowserTools: whether paired browsers may call them; on by default. Change it
    ///     later with `setAllowsBrowserTools(_:)`.
    ///   - agents: the host's MCP server and its recent activity, sent to paired browsers that
    ///     ask (protocol version 6). Nil (the default) sends none.
    ///   - deviceSessions: keeps one person per device. Nil (the default) lets every paired
    ///     client use every device at once.
    ///   - deviceSound: whether clients that ask hear the devices' sound (`DeviceSoundHub`);
    ///     `DeviceSoundHub.defaultEnabled` (off) by default. Change it later with
    ///     `setDeviceSound(_:)`.
    ///   - allowsLiveView: whether anyone may open a live view of a device. Off refuses every
    ///     stream, the holder's too; tools and screenshots stay.
    ///   - log: receives a line for each input a client sends and each input the device refused,
    ///     for diagnosing remote control. Ignored by default.
    ///   - logsStreamStatistics: whether `log` also gets a line per running stream once a second
    ///     (frames from the display, encoded, held, sent; encode time; bytes queued). Off by
    ///     default.
    ///   - environment: where the stream settings for browsers are read from (`TETHER_MAX_SIZE`
    ///     and the like, `docs/remote.md`); this process's environment by default.
    public init(
        registry: DeviceRegistry,
        store: any RemoteSecureStore = KeychainSecureStore(service: RemoteControlServer.keychainService),
        hostName: String? = nil,
        port: NWEndpoint.Port = .any,
        advertises: Bool = true,
        browserPort: NWEndpoint.Port? = nil,
        webRoot: URL? = nil,
        webAPIOnly: Bool = false,
        browserAllowedHosts: [String] = [],
        allowsBrowserNetwork: Bool = false,
        browserNetworkPort: NWEndpoint.Port = RemoteControlServer.defaultBrowserNetworkPort,
        allowsTailscale: Bool = false,
        localHostName: (@Sendable () -> String?)? = nil,
        toolRunner: (any RemoteToolRunner)? = nil,
        allowsBrowserTools: Bool = true,
        agents: AgentActivityFeed? = nil,
        deviceSessions: DeviceSessions? = nil,
        allowsSimulatorNetwork: Bool = false,
        deviceSound: Bool = DeviceSoundHub.defaultEnabled,
        browserMicrophone: Bool = false,
        allowsLiveView: Bool = true,
        log: @escaping @Sendable (String) -> Void = { _ in },
        logsStreamStatistics: Bool = false,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) throws {
        browserVideo = BrowserVideoSettings(environment: environment)
        self.toolRunner = toolRunner
        self.allowsLiveView = allowsLiveView
        self.agentFeed = agents
        self.deviceSessions = deviceSessions
        let sound = DeviceSoundHub(registry: registry, enabled: deviceSound, keepsHeldSimulatorsMuted: deviceSessions != nil)
        self.deviceSound = sound
        microphones = BrowserMicrophones(enabled: browserMicrophone)
        self.browserRecordings = BrowserRecordings(downloads: browserDownloads)
        self.browserHosts = BrowserHostPolicy(BrowserHostList(parsing: browserAllowedHosts).names)
        self.requestedNetworkPort = browserNetworkPort
        self.certificates = BrowserCertificateStore(store: store, commonName: Tether.identity.displayName)
        self.localHostName = localHostName ?? { LocalNetworkNames.systemLocalHostName() }
        self.tailnetResolver = Mutex(TailnetNameResolver())
        self.log = log
        self.logsStreamStatistics = logsStreamStatistics
        let liveCounts = HostLiveCounts()
        self.liveCounts = liveCounts
        self.liveCountsTask = logsStreamStatistics ? Task.detached(priority: .utility) {
            var last = ""
            while !Task.isCancelled {
                let line = liveCounts.describe()
                if line != last {
                    last = line
                    log(line)
                }
                try? await Task.sleep(for: .seconds(1))
            }
        } : nil
        self.advertises = advertises
        self.requestedBrowserPort = browserPort
        self.webAPIOnly = webAPIOnly
        self.webRoot = webAPIOnly || browserPort == nil ? nil : (webRoot ?? Self.bundledWebRoot)
        self.registry = registry
        self.credentials = try HostCredentials(store: store)
        self.hostID = credentials.hostID
        self.hostName = hostName ?? Self.advertisedName(computerName: Self.computerName(), identity: Tether.identity)
        self.requestedPort = port
        let clients = try credentials.loadClients()
        self.state = Mutex(State(
            tailscaleAllowed: allowsTailscale, clients: clients, networkAllowed: allowsBrowserNetwork, toolsAllowed: allowsBrowserTools,
            simulatorAccess: deviceSessions != nil && allowsSimulatorNetwork && allowsBrowserTools ? SessionAccessGrant() : nil
        ))
        self.statusBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .stopped)
        self.pairingBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .closed)
        self.clientsBroadcaster = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: clients)
        self.browserBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .off)
        self.networkBroadcaster = Broadcaster(delivery: .everyValue, replaysLatest: true, initial: .off)
        self.tailnetBroadcaster = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: TailnetNames())
        let deviceUpdates = registry.deviceUpdates()
        let closings = registry.sessionClosings()
        var soundTasks = [
            Task.detached {
                for await devices in deviceUpdates { await sound.devicesChanged(devices) }
            },
            Task.detached {
                for await id in closings { await sound.sessionClosed(id.rawValue) }
            },
        ]
        if let deviceSessions {
            soundTasks.append(Task.detached {
                for await states in await deviceSessions.updates() {
                    await sound.hold(Set(states.map(\.deviceID)))
                }
            })
        }
        self.soundTasks = soundTasks
    }

    deinit {
        liveCountsTask?.cancel()
        for task in soundTasks { task.cancel() }
        stop()
    }

    // MARK: Running

    public var status: RemoteServerStatus { state.withLock { $0.status } }

    /// The status now, then every change.
    public func statusUpdates() -> AsyncStream<RemoteServerStatus> { statusBroadcaster.stream() }

    /// Starts listening on the local network and advertising over Bonjour, then browser access if
    /// it was asked for. Returns once the listeners are ready. Does nothing when already running.
    /// Browser access failing does not make this throw; it shows in `browserStatus`.
    public func start() async throws {
        try await startNetworkListener()
        await soundStop.withLock { $0 }?.value
        await deviceSound.setServing(true)
        // Read before anything is reported while the tailnet may connect, so the first page
        // addresses and pairing links have its names.
        if allowsTailscale { await refreshTailnet() }
        startTailnetMonitor()
        // Again when browser access failed before: `start()` retries it.
        if let requestedBrowserPort, isListening {
            await startBrowserAccess(port: requestedBrowserPort)
            // Again when network access failed before, with browser access already running.
            await startNetworkAccess()
        }
    }

    private var isListening: Bool { state.withLock { $0.listener != nil } }

    private func startNetworkListener() async throws {
        if isListening { return }
        do {
            try await listen(on: requestedPort)
        } catch RemoteServerError.listenerFailed(let message) where requestedPort != .any {
            log("remote: port \(requestedPort) could not be used (\(message)); listening on a port the system chooses")
            try await listen(on: .any)
        }
    }

    /// A listener for iPhones and iPads on `port`, advertised over Bonjour unless `advertises` is
    /// off. `acceptLocalOnly` lets the system refuse routed peers, which it must not while tailnet
    /// peers are admitted (`NetworkReach.acceptsLocalOnly`).
    private func makeListener(on port: NWEndpoint.Port, acceptLocalOnly: Bool, reusingPort: Bool = false) throws -> NWListener {
        let parameters = RemoteChannel.parameters()
        parameters.acceptLocalOnly = acceptLocalOnly
        // A listener that replaces one on the same port binds it while connections the old one
        // accepted still use it.
        parameters.allowLocalEndpointReuse = reusingPort
        let listener = try NWListener(using: parameters, on: port)
        var txt = NWTXTRecord()
        txt[RemoteService.hostIDKey] = hostID
        txt[RemoteService.versionsKey] = RemoteService.versionsText
        if advertises {
            listener.service = NWListener.Service(name: hostName, type: RemoteService.bonjourType, txtRecord: txt)
        }
        listener.newConnectionHandler = { [weak self] connection in
            self?.accept(connection, framing: .stream)
        }
        return listener
    }

    /// Starts the listener iPhones and iPads use on `port` and returns once it is ready, or throws
    /// if it fails first (and is then forgotten, so the caller may try another port).
    private func listen(on port: NWEndpoint.Port, reusingPort: Bool = false) async throws {
        let acceptLocalOnly = state.withLock { !$0.tailscaleAllowed }
        let listener: NWListener
        do {
            listener = try makeListener(on: port, acceptLocalOnly: acceptLocalOnly, reusingPort: reusingPort)
        } catch {
            setStatus(.failed(error.localizedDescription))
            throw RemoteServerError.listenerFailed(error.localizedDescription)
        }
        state.withLock { state in
            state.listener = listener
            state.listenerAcceptsLocalOnly = acceptLocalOnly
        }
        if !status.isRunning { setStatus(.starting) }

        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            let once = OnceFlag()
            listener.stateUpdateHandler = { [weak self, weak listener] newState in
                guard let self, let listener else { return }
                switch newState {
                case .ready:
                    self.updateRunningStatus()
                    if once.claim() { continuation.resume() }
                case .failed(let error):
                    if once.claim() {
                        // Failed before it was ready: forget it and let the caller decide.
                        listener.stateUpdateHandler = nil
                        listener.cancel()
                        self.state.withLock { state in
                            if state.listener === listener { state.listener = nil }
                        }
                        self.setStatus(.failed(error.localizedDescription))
                        continuation.resume(throwing: RemoteServerError.listenerFailed(error.localizedDescription))
                    } else {
                        self.stop()
                        self.setStatus(.failed(error.localizedDescription))
                    }
                case .waiting(let error):
                    // No usable network yet: keep waiting, but tell the caller it is up.
                    self.state.withLock { state in
                        guard state.listener === listener else { return }
                        self.report(.failed(error.localizedDescription), in: &state)
                    }
                    if once.claim() { continuation.resume() }
                case .cancelled:
                    if once.claim() { continuation.resume(throwing: RemoteServerError.notRunning) }
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
    }

    /// Replaces the listener iPhones and iPads use when whether it accepts local peers only no
    /// longer matches the permissions, on the same port (connected devices stay connected). If
    /// the port cannot be had again, the system chooses one; Bonjour advertises it either way.
    private func matchListenerToPermissions() async {
        let replaced = state.withLock { state -> (NWListener, NWEndpoint.Port)? in
            guard let listener = state.listener, state.listenerAcceptsLocalOnly == state.tailscaleAllowed,
                  let port = listener.port
            else { return nil }
            state.listener = nil
            return (listener, port)
        }
        guard let (old, port) = replaced else { return }
        await Self.cancel(old)
        do {
            try await listen(on: port, reusingPort: true)
        } catch {
            log("remote: port \(port) could not be used again (\(Self.message(error))); listening on a port the system chooses")
            try? await listen(on: .any)
        }
    }

    /// Cancels `listener` and returns once it has let go of its port (or after a second).
    private static func cancel(_ listener: NWListener) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let once = OnceFlag()
            listener.stateUpdateHandler = { state in
                if case .cancelled = state, once.claim() { continuation.resume() }
            }
            listener.cancel()
            DispatchQueue.global().asyncAfter(deadline: .now() + 1) {
                if once.claim() { continuation.resume() }
            }
        }
        listener.stateUpdateHandler = nil
    }

    /// Stops listening, browser access too, disconnects every client and closes pairing.
    public func stop() {
        microphones.stopAll()
        soundStop.withLock { task in
            let previous = task
            task = Task { [deviceSound] in
                await previous?.value
                await deviceSound.setServing(false)
            }
        }
        let (listener, sessions, polling, monitor, wasStopped, afterStoppingPairing) = state.withLock { state in
            state.simulatorAccess?.revoke()
            state.simulatorAccess = nil
            // Clearing established below means the closing connections cannot
            // report their own last departure. Cover their in-flight calls too.
            stopBrowserCaptures(clients: state.clients)
            defer {
                state.listener = nil
                state.sessions = [:]
                state.addresses = [:]
                state.tailnetSessions = []
                state.established = [:]
                state.tailnetMonitor = nil
                state.afterStoppingPairing = nil
            }
            // Marked stopped under the lock every opening checks the status under, and the code
            // open closed and published under it too: a code opened a moment before is closed,
            // and none opens after. Subscribers are told below, last, as before.
            let wasStopped = state.status == .stopped
            if state.listener != nil || !state.sessions.isEmpty { state.status = .stopped }
            let polling = closePairing(in: &state)
            return (
                state.listener, Array(state.sessions.values), polling, state.tailnetMonitor, wasStopped,
                state.afterStoppingPairing
            )
        }
        afterStoppingPairing?()
        polling?.cancel()
        monitor?.cancel()
        stopBrowserAccess()
        setBrowserStatus(.off)
        // At once: the host may exit before its sessions have closed.
        uploadFolders.removeAll()
        guard listener != nil || !sessions.isEmpty else { return }
        listener?.stateUpdateHandler = nil
        listener?.cancel()
        for session in sessions {
            Task { await session.close(reason: .serverStopping) }
        }
        // Again, in case the listener reported a status since: stopped is the last word.
        state.withLock { $0.status = .stopped }
        if !wasStopped { statusBroadcaster.send(.stopped) }
    }

    /// Turns device sound on or off for every client (see `DeviceSoundHub`).
    public func setDeviceSound(_ enabled: Bool) async {
        await deviceSound.setEnabled(enabled)
    }

    public func setAllowsBrowserMicrophone(_ allowed: Bool) {
        guard microphones.setEnabled(allowed) else { return }
        for session in state.withLock({ Array($0.sessions.values) }) {
            Task { await session.microphonePermissionChanged() }
        }
    }

    /// Whether a connected client streams the device, opens it or installs an app on it now.
    public func isUsing(_ deviceID: DeviceID) async -> Bool {
        for session in state.withLock({ Array($0.sessions.values) }) where await session.uses(deviceID.rawValue) {
            return true
        }
        return false
    }

    // MARK: Device list

    /// Sets the order clients are sent the devices in; nil (the default) keeps the registry's.
    /// The browser page's Recent order keeps it. It is asked each time a list is sent, so a change
    /// of what it orders by shows with the next device update, not at once.
    public func setDeviceOrder(_ order: RemoteDeviceOrder?) {
        state.withLock { $0.deviceOrder = order }
    }

    /// The devices served now, in the order clients are sent them, for reporting them elsewhere
    /// (a fleet hub's list of this Mac's devices).
    public func devices() async -> [DeviceDescriptor] {
        await ordered(registry.devices())
    }

    public func deviceCatalogs() async -> [BackendCatalog] {
        await registry.catalogs()
    }

    public func rescanDevices() async {
        await registry.refresh()
    }

    /// The registry's device list now, then whenever it changes; read `devices()` for the order
    /// clients are sent them in.
    public func deviceUpdates() -> AsyncStream<[DeviceDescriptor]> { registry.deviceUpdates() }

    func ordered(_ devices: [DeviceDescriptor]) async -> [DeviceDescriptor] {
        guard let order = state.withLock({ $0.deviceOrder }) else { return devices }
        return await order(devices)
    }

    // MARK: Pairing

    public var pairingState: RemotePairingState { state.withLock { $0.pairing } }

    /// The pairing state now, then every change.
    public func pairingUpdates() -> AsyncStream<RemotePairingState> { pairingBroadcaster.stream() }

    /// A reusable browser token for the lifetime of a standalone server.
    /// No timer or pairing sheet is needed. The gate still enforces its failure budget.
    public func beginBrowserSession() throws -> String {
        guard browserPageURL != nil else { throw RemoteServerError.browserAccessOff }
        // The link replaces any code a hub opened for a member; what pairs with it is someone
        // at the Mac.
        let (token, polling) = state.withLock { state in
            let token = gate.openSession()
            Self.remember(OpenedCode(generation: gate.generation(), member: nil, openedAt: nil), in: &state)
            // The code it replaced no longer works: nobody is shown it any more.
            switch state.pairing {
            case .open, .coolingDown, .openForMember: publish(.closed, in: &state)
            case .closed, .expired, .paired: break
            }
            defer { state.pairingTask = nil }
            return (token, state.pairingTask)
        }
        polling?.cancel()
        return token
    }

    /// Notes who the code the gate opened last is for. Called under the state lock that the
    /// opening ran under too, so the gate's generation is that of this opening.
    private static func remember(_ code: OpenedCode, in state: inout State) {
        state.openedCodes.append(code)
        state.openedCodes.removeFirst(max(0, state.openedCodes.count - rememberedCodes))
    }

    public var browserSessionAttemptsLeft: Int {
        switch gate.status() {
        case .open(_, _, let attempts), .coolingDown(_, _, let attempts): Int(attempts)
        default: 0
        }
    }

    /// How the pairing gate stands now, without its code.
    public var pairingOpening: PairingOpening { state.withLock { opening(in: $0) } }

    /// Whether a code a fleet hub opened for one of its members is open and fresh, so that an
    /// opening with `PairingCondition.noMemberIsPairing` would be refused now.
    public var memberIsPairing: Bool { state.withLock { memberIsPairing(in: $0) } }

    /// The gate's opening, read under the state lock every opening takes.
    private func opening(in state: State) -> PairingOpening {
        let generation = gate.generation()
        let opened = state.openedCodes.last { $0.generation == generation }
        let usable = switch gate.status() {
        case .open, .coolingDown: true
        // Closed while its state is still published as open: only a pairing closes the gate
        // without publishing that (see `pollPairing`), so the code has just paired somebody, and
        // is in use until the server has recorded them.
        case .closed:
            switch state.pairing {
            case .open, .coolingDown, .openForMember: true
            case .closed, .expired, .paired: false
            }
        case .spent: false
        }
        return PairingOpening(generation: generation, openedAt: usable ? opened?.openedAt : nil, isForMember: opened?.member != nil)
    }

    private func memberIsPairing(in state: State) -> Bool {
        let opening = opening(in: state)
        return opening.isForMember && opening.isFresh(within: state.freshPairingCode)
    }

    /// Opens pairing with a new code, in place of any code open, and returns the state of this
    /// opening. Show the code, or a QR code of the `uri`, on the Mac; the device enters it.
    /// `member` is the fleet member a hub asked for the code for: the pairing made with it is
    /// theirs (see `PairedClient.member`), and its code is published as `openForMember`, without
    /// the code, so only this call's caller has it. Nil makes a pairing of someone at the Mac.
    /// `condition` says when the code open may be replaced; when it may not, this throws and
    /// opens nothing.
    ///
    /// A request at the Mac refused because a member's code is fresh holds the next code for the
    /// Mac: for `freshPairingCode` after the refusal, or until someone at the Mac opens a code, a
    /// code for a member throws `RemoteServerError.heldForTheMac`. So the member's code has its
    /// time once, and a member who asks again as soon as it is no longer fresh cannot keep the
    /// Mac's agents and command line out; one who gave up keeps members out no longer than that.
    @discardableResult
    public func beginPairing(
        minutes: UInt32 = 5, member: FleetMember? = nil, when condition: PairingCondition = .always
    ) throws -> RemotePairingState {
        let addresses = currentPairingAddresses()
        state.withLock { state in
            defer { state.beforeOpeningPairing = nil }
            return state.beforeOpeningPairing
        }?()
        // Whether the server runs and the condition are checked, the code opens, and its state is
        // read and published, under one lock: a stop, or another party who opens or closes a code,
        // a moment later neither changes what this call returns nor has its own state overwritten
        // by this one's.
        let opened = state.withLock { state -> Result<(RemotePairingState, Task<Void, Never>?, (@Sendable () -> Void)?), RemoteServerError> in
            guard state.status.isRunning || state.status == .starting else { return .failure(.notRunning) }
            switch condition {
            case .always: break
            case .noMemberIsPairing:
                if memberIsPairing(in: state) {
                    if member == nil { state.macRefusedAt = .now }
                    return .failure(.memberIsPairing)
                }
            case .nothingOpenedSince(let generation):
                if gate.generation() != generation { return .failure(.pairingChanged) }
            }
            if member == nil {
                state.macRefusedAt = nil
            } else if let refused = state.macRefusedAt, ContinuousClock.now - refused < state.freshPairingCode {
                return .failure(.heldForTheMac)
            }
            state.pairingAddresses = addresses
            _ = gate.openForMinutes(minutes: minutes)
            let generation = gate.generation()
            Self.remember(OpenedCode(generation: generation, member: member, openedAt: .now), in: &state)
            let pairing = Self.pairingState(gate.status(), hostID: hostID, hostName: hostName, addresses: addresses) ?? .closed
            let forMember = member != nil
            publish(Self.published(pairing, forMember: forMember), in: &state)
            let previous = state.pairingTask
            state.pairingTask = Task { [weak self] in
                var unusedPolls = 0
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(250))
                    guard let self, !Task.isCancelled else { return }
                    if !self.pollPairing(generation: generation, forMember: forMember, unusedPolls: &unusedPolls) { return }
                }
            }
            defer { state.afterOpeningPairing = nil }
            return .success((pairing, previous, state.afterOpeningPairing))
        }
        let (pairing, previous, afterOpening) = try opened.get()
        previous?.cancel()
        afterOpening?()
        return pairing
    }

    /// Closes pairing; the code shown stops working. With `keepingMembersCode`, a code a fleet
    /// hub opened for one of its members stays open, and only one opened at the Mac closes: what
    /// the pairing sheet does when it is closed. Whose the code is is read under the lock every
    /// opening takes, so a member's code opened a moment before is never closed this way.
    public func cancelPairing(keepingMembersCode: Bool = false) {
        state.withLock { state -> Task<Void, Never>? in
            if keepingMembersCode, opening(in: state).isForMember { return nil }
            return closePairing(in: &state)
        }?.cancel()
    }

    /// Closes the gate and publishes `.closed`, under the state lock its caller holds. Returns the
    /// task polling the closed code, for the caller to cancel once the lock is let go. A client
    /// that has already spent the code is still recorded for whom it was opened.
    private func closePairing(in state: inout State) -> Task<Void, Never>? {
        defer { state.pairingTask = nil }
        gate.close()
        publish(.closed, in: &state)
        return state.pairingTask
    }

    /// Updates the published state of the code opened as `generation` from the gate. Returns
    /// false once that code's pairing has ended. Reads the gate and publishes under the state
    /// lock, which every opening and closing publishes under too, so their states are never
    /// overwritten by this one's.
    private func pollPairing(generation: UInt64, forMember: Bool, unusedPolls: inout Int) -> Bool {
        state.withLock { state in
            state.pairingPolls += 1
            // Another code or a browser link took the gate since, and published its own state.
            guard gate.generation() == generation else { return false }
            switch state.pairing {
            case .closed, .expired, .paired: return false
            case .open, .coolingDown, .openForMember: break
            }
            let status = gate.status()
            switch status {
            case .closed:
                // Whatever else closes the gate publishes `.closed` itself, under this lock, so
                // this is a pairing: it closes the code, and the server records it and publishes
                // `.paired` a moment later. Only a code still closed without that after a few
                // polls is published closed: it paired somebody the server does not record, a
                // member the hub dropped meanwhile.
                unusedPolls += 1
                guard unusedPolls >= 3 else { return true }
                publish(.closed, in: &state)
                return false
            case .spent:
                // It ran out of time or attempts, and no pairing can follow.
                publish(Self.published(.expired, forMember: forMember), in: &state)
                return false
            case .open, .coolingDown:
                let next = Self.pairingState(status, hostID: hostID, hostName: hostName, addresses: state.pairingAddresses) ?? .closed
                publish(Self.published(next, forMember: forMember), in: &state)
                return next != .closed
            }
        }
    }

    /// What subscribers are told of a code's state. A code a fleet hub opened for one of its
    /// members is theirs alone: it is `openForMember`, without the code or its link, while it
    /// lasts, and closed once it ran out.
    private static func published(_ pairing: RemotePairingState, forMember: Bool) -> RemotePairingState {
        guard forMember else { return pairing }
        switch pairing {
        case .open, .coolingDown, .openForMember: return .openForMember
        case .expired: return .closed
        case .closed, .paired: return pairing
        }
    }

    /// The addresses a new pairing link offers: see `NetworkReach.pairingAddresses`, for the
    /// listener's port now.
    private func currentPairingAddresses() -> [PairingAddress] {
        guard let port = state.withLock({ $0.listener?.port?.rawValue }) else { return [] }
        return companionReach().pairingAddresses(port: port)
    }

    static func pairingState(
        _ status: PairingStatus, hostID: String, hostName: String, addresses: [PairingAddress] = []
    ) -> RemotePairingState? {
        let now = Date()
        func uri(_ code: String) -> String {
            remotePairingUri(link: PairingLink(hostId: hostID, hostName: hostName, code: code, addresses: addresses))
        }
        switch status {
        case .closed:
            return nil
        case .open(let code, let expiresIn, let attemptsLeft):
            guard let expiresIn else { return nil }
            return .open(code: code, uri: uri(code), expiresAt: now.addingTimeInterval(expiresIn).rounded, attemptsLeft: Int(attemptsLeft))
        case .coolingDown(let code, let retryIn, let attemptsLeft):
            return .coolingDown(code: code, uri: uri(code), retryAt: now.addingTimeInterval(retryIn).rounded, attemptsLeft: Int(attemptsLeft))
        case .spent:
            return .expired
        }
    }

    // MARK: Paired devices

    public var pairedClients: [PairedClient] { state.withLock { $0.clients } }

    /// Called with the clients whose pairing has ended, or was replaced by one with another key
    /// under the same identifier: what was allowed to them ends with it.
    public func setOnUnpaired(_ handler: (@Sendable (Set<String>) -> Void)?) {
        onUnpaired.withLock { $0 = handler }
    }

    private func unpaired(_ clientIDs: Set<String>) {
        guard !clientIDs.isEmpty else { return }
        onUnpaired.withLock { $0 }?(clientIDs)
    }

    /// The paired devices now, then every change.
    public func pairedClientUpdates() -> AsyncStream<[PairedClient]> { clientsBroadcaster.stream() }

    /// One row per browser identity even if it has several tabs open.
    public var connectedBrowsers: [PairedClient] {
        state.withLock { state in
            let ids = Set(state.established.compactMap { session, id in
                state.sessions[session]?.isBrowser == true ? id : nil
            })
            return state.clients.filter { ids.contains($0.id) }
        }
    }

    /// Revoke browser identities, including offline ones, before closing their active tabs.
    public func disconnectBrowsers(id: String?) async throws -> [String] {
        let (removed, clients, sessions) = state.withLock { state in
            let ids = state.browserClientIDs.filter { id == nil || id == $0 }
            state.browserClientIDs.subtract(ids)
            state.clients.removeAll { ids.contains($0.id) }
            let sessions = state.established.compactMap { key, client in
                ids.contains(client) ? state.sessions[key] : nil
            }
            return (ids, state.clients, sessions)
        }
        guard !removed.isEmpty else { return [] }
        unpaired(removed)
        try credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        for session in sessions { await session.close(reason: .revoked) }
        return removed.sorted()
    }

    /// Forgets a paired device and disconnects it. It must pair again to connect.
    public func revoke(_ clientID: String) throws {
        let (clients, sessions, person) = state.withLock { state -> ([PairedClient], [HostClientSession], SessionPerson?) in
            let removed = state.clients.first { $0.id == clientID }
            state.browserClientIDs.remove(clientID)
            state.clients.removeAll { $0.id == clientID }
            let ids = state.established.filter { $0.value == clientID }.map(\.key)
            // A member's sessions end with the last of their pairings.
            let person = removed.flatMap { removed in
                removed.member.map { member in state.clients.contains { $0.member?.id == member.id } } == true
                    ? nil : Self.sessionPerson(for: removed)
            }
            return (state.clients, ids.compactMap { state.sessions[$0] }, person)
        }
        unpaired([clientID])
        try credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        if let person, let deviceSessions {
            Task { await deviceSessions.endSessions(ofPerson: person.key) }
        }
        for session in sessions {
            Task { await session.close(reason: .revoked) }
        }
    }

    /// Forgets the pairings made for fleet members, disconnects those clients and ends their
    /// sessions: every member's when the Mac leaves the hub that asked for them, or with
    /// `members`, the hub's roster, those of members it no longer lists. A code opened for such a
    /// member closes, and one they spent but the server has not recorded yet records nothing.
    /// Pairings made at the Mac stay. Members' pairings are never stored (see
    /// `PairedClient.member`), so no later run has them either.
    public func forgetMemberPairings(notIn members: Set<String>? = nil) {
        let gone = { (member: FleetMember?) -> Bool in
            guard let member else { return false }
            return members.map { !$0.contains(member.id) } ?? true
        }
        let (forgotten, clients, sessions, polling) = state.withLock { state in
            let forgotten = state.clients.filter { gone($0.member) }
            let ids = Set(forgotten.map(\.id))
            state.clients.removeAll { ids.contains($0.id) }
            state.browserClientIDs.subtract(ids)
            let sessions = state.established.compactMap { key, client in
                ids.contains(client) ? state.sessions[key] : nil
            }
            // The code the gate holds is the one opened last. It closes under the lock it was
            // found under, so a code someone opens a moment later stays open.
            let polling = state.openedCodes.last.map { gone($0.member) } == true ? closePairing(in: &state) : nil
            state.openedCodes.removeAll { gone($0.member) }
            return (forgotten, state.clients, sessions, polling)
        }
        polling?.cancel()
        guard !forgotten.isEmpty else { return }
        unpaired(Set(forgotten.map(\.id)))
        clientsBroadcaster.send(clients)
        if let deviceSessions {
            let people = Set(forgotten.map { Self.sessionPerson(for: $0).key })
            Task { for person in people { await deviceSessions.endSessions(ofPerson: person) } }
        }
        for session in sessions {
            Task { await session.close(reason: .revoked) }
        }
    }

    // MARK: Connections

    private func accept(_ connection: NWConnection, framing: RemoteChannel.Framing = .stream) {
        // iPhones and iPads come from the local network, or from the tailnet while that is
        // allowed (`NetworkReach`). Browsers come only over loopback, and the WebSocket listener
        // takes nothing else.
        let channel = RemoteChannel(connection: connection, label: "dev.tether.remote.client", framing: framing)
        let allowed: (String) -> Bool = switch framing {
        case .stream: { [self] in companionReach().admits(peer: $0, localEndpoint: BrowserAccess.localAddress(of: connection)) }
        case .webSocket: BrowserAccess.isLoopbackAddress
        }
        guard let address = channel.remoteAddress, allowed(address) else {
            connection.cancel()
            return
        }
        let trusted = state.withLock { $0.clients.map(\.trusted) }
        let config = HostConfig(hostId: hostID, hostName: hostName, identity: credentials.identity, versions: remoteProtocolVersions())
        guard let hostConnection = try? RemoteHostConnection(config: config, trusted: trusted, gate: gate) else {
            connection.cancel()
            return
        }
        let session = HostClientSession(
            link: HostLink(channel: channel, connection: hostConnection), registry: registry, server: self,
            isBrowser: framing == .webSocket
        )
        let admitted = state.withLock { state -> Bool in
            guard state.listener != nil else { return false }
            let pending = state.sessions.values
                .filter { state.established[$0.id] == nil && $0.isBrowser == session.isBrowser }
                .map { state.addresses[$0.id] ?? "" }
            guard Self.admitsHandshake(from: address, pending: pending) else { return false }
            state.sessions[session.id] = session
            state.addresses[session.id] = address
            if remoteIsTailscaleAddress(address: address) { state.tailnetSessions.insert(session.id) }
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
            await session.run(
                handshakeTimeout: Self.handshakeTimeout,
                silenceLimit: framing == .webSocket ? self.browserSilenceLimit : nil
            )
        }
    }

    /// Whether one more connection from `address` may start its handshake. `pending` holds the
    /// addresses of the connections of its kind, devices or browser pages, that have not finished
    /// theirs.
    static func admitsHandshake(from address: String, pending: [String]) -> Bool {
        guard pending.count < maxPendingConnections else { return false }
        // What comes from this Mac shares one address: every browser page does, through the page
        // server. It is held to the overall limit only.
        if BrowserAccess.isLoopbackAddress(address) { return true }
        return pending.filter { $0 == address }.count < maxPendingConnectionsPerAddress
    }

    /// Records a client that has just paired, for the party its code was opened for: `generation`
    /// is the gate's generation of that code. A code no longer listed records nothing, since it
    /// was opened for a member whose pairings the Mac has forgotten since, or replaced too long
    /// ago to tell; the session that follows finds no pairing and closes.
    func clientPaired(_ client: TrustedClient, browser: Bool, generation: UInt64?) {
        let recorded = state.withLock { state -> (PairedClient, [PairedClient], Bool)? in
            guard let generation, let opened = state.openedCodes.last(where: { $0.generation == generation }) else {
                return nil
            }
            let paired = PairedClient(
                id: client.clientId, name: client.clientName, publicKey: client.publicKey, pairedAt: Date(),
                member: opened.member
            )
            let isAnother = state.clients.contains { $0.id == paired.id && $0.publicKey != paired.publicKey }
            state.clients.removeAll { $0.id == paired.id }
            state.clients.append(paired)
            if browser { state.browserClientIDs.insert(paired.id) }
            else { state.browserClientIDs.remove(paired.id) }
            return (paired, state.clients, isAnother)
        }
        guard let (paired, clients, isAnother) = recorded else { return }
        if isAnother { unpaired([paired.id]) }
        try? credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        // Pairing ends with this code only while it is the code the gate holds: a code opened
        // since stays open, and keeps its state and its polling.
        let task = state.withLock { state -> Task<Void, Never>? in
            guard gate.generation() == generation else { return nil }
            defer { state.pairingTask = nil }
            publish(.paired(paired), in: &state)
            return state.pairingTask
        }
        task?.cancel()
    }

    /// Records a session whose handshake has ended. Returns why it has to close instead, or nil
    /// if it may go on.
    func sessionEstablished(_ session: HostClientSession, clientID: String) -> GoodbyeReason? {
        let (clients, refusal) = state.withLock { state -> ([PairedClient]?, GoodbyeReason?) in
            // Remote control was turned off while the handshake ran. The client is told so and
            // keeps its pairing: it was not removed.
            guard state.sessions[session.id] != nil else { return (nil, .serverStopping) }
            // A reconnect may have taken a snapshot of the trust list before revocation.
            guard let index = state.clients.firstIndex(where: { $0.id == clientID }) else { return (nil, .revoked) }
            state.established[session.id] = clientID
            browserCapture.clientReturned(clientID)
            state.clients[index].lastConnectedAt = Date()
            return (state.clients, nil)
        }
        guard let clients else { return refusal }
        try? credentials.saveClients(clients)
        clientsBroadcaster.send(clients)
        updateRunningStatus()
        return nil
    }

    func sessionEnded(_ session: HostClientSession) {
        let removed = state.withLock { state in
            let clientID = state.established.removeValue(forKey: session.id)
            let removed = state.sessions.removeValue(forKey: session.id) != nil
            state.addresses[session.id] = nil
            state.tailnetSessions.remove(session.id)
            // The client is gone once its last session is: a page open in two tabs is not.
            // Record this before a new tab can cancel the departure. Never
            // deliver an earlier departure after a later connection.
            if let clientID, !state.established.values.contains(clientID), let toolRunner {
                let name = state.clients.first { $0.id == clientID }?.name ?? "Browser"
                browserCapture.clientLeft(clientID, name: name, runner: toolRunner, log: log)
            }
            return removed
        }
        if removed { updateRunningStatus() }
        if let deviceSessions {
            Task { await deviceSessions.disconnect(session.id) }
        }
        browserDownloads.sessionEnded(session.id)
    }

    /// The person a paired client belongs to, for `DeviceSessions`.
    func sessionPerson(forClient clientID: String) -> SessionPerson? {
        state.withLock { state in state.clients.first { $0.id == clientID } }.map(Self.sessionPerson(for:))
    }

    static func sessionPerson(for client: PairedClient) -> SessionPerson {
        client.member.map { SessionPerson.member(id: $0.id, name: $0.name) }
            ?? .pairing(clientID: client.id, name: client.name)
    }

    // MARK: Browser access

    public var browserStatus: BrowserAccessStatus { state.withLock { $0.browserStatus } }

    /// Whether at least one paired remote client (such as a browser UI) is currently authenticated
    /// and connected to this host.
    public var hasConnectedClients: Bool { state.withLock { !$0.established.isEmpty } }

    /// The browser access status now, then every change.
    public func browserStatusUpdates() -> AsyncStream<BrowserAccessStatus> { browserBroadcaster.stream() }

    /// `http://localhost:<port>/` while browser access runs.
    public var browserPageURL: URL? {
        if case .running(let pageURL) = browserStatus { pageURL } else { nil }
    }

    /// The host names the page may be reached under besides `localhost`, `127.0.0.1` and `[::1]`.
    public var browserAllowedHosts: [BrowserHostName] { browserHosts.extra }

    /// Replaces the extra host names, at once for every request that follows, running or not.
    /// Returns how the entries were read: the names now allowed, and the entries that were not
    /// names and were left out.
    @discardableResult
    public func setBrowserAllowedHosts(_ entries: [String]) -> BrowserHostList {
        let list = BrowserHostList(parsing: entries)
        browserHosts.extra = list.names
        return list
    }

    /// Opens pairing (as `beginPairing(when:)` does) and returns the state of this opening with the
    /// page's address with its code in the fragment, `http://localhost:<port>/#pair=<code>`: opened
    /// in a browser on this Mac, the page pairs without asking for the code. The fragment never
    /// leaves the browser. Read the code from `pairing`, not from `pairingState` afterwards, which
    /// may already hold a code someone else opened.
    public func beginBrowserPairing(
        minutes: UInt32 = 5, when condition: PairingCondition = .always
    ) throws -> (pairing: RemotePairingState, url: URL) {
        guard let page = browserPageURL else { throw RemoteServerError.browserAccessOff }
        let pairing = try beginPairing(minutes: minutes, when: condition)
        guard case .open(let code, _, _, _) = pairing else { throw RemoteServerError.notRunning }
        return (pairing, BrowserAccess.pairingURL(page: page, code: code))
    }

    private func startBrowserAccess(port: NWEndpoint.Port) async {
        let token = UUID()
        let proceed = state.withLock { state -> Bool in
            guard state.browserToken == nil else { return false }
            state.browserToken = token
            return true
        }
        guard proceed else { return }
        setBrowserStatus(.starting)
        guard webRoot != nil || webAPIOnly else {
            browserAccessFailed("The web client's files are missing. Build them, pass --web-root, or use --web-api-only for a separately hosted page.", token: token)
            return
        }

        let onFailure: @Sendable (String) -> Void = { [weak self] message in
            self?.browserAccessFailed(message, token: token)
        }
        do {
            // The WebSocket listener first, on a port of its own that only the page server uses.
            let relayToken = BrowserAccess.makeRelayToken()
            let parameters = BrowserAccess.webSocketParameters(token: relayToken, queue: queue)
            let webSocketListener: NWListener
            do {
                webSocketListener = try NWListener(using: parameters, on: .any)
            } catch {
                throw RemoteServerError.listenerFailed(error.localizedDescription)
            }
            webSocketListener.newConnectionHandler = { [weak self] connection in
                self?.accept(connection, framing: .webSocket)
            }
            guard state.withLock({ state -> Bool in
                guard state.browserToken == token else { return false }
                state.webSocketListener = webSocketListener
                return true
            }) else { return }
            try await BrowserAccess.start(webSocketListener, queue: queue, onFailure: onFailure)
            guard let webSocketPort = webSocketListener.port else { throw RemoteServerError.notRunning }
            let upstream = WebSocketUpstream(port: webSocketPort, token: relayToken)

            let webServer = WebClientServer(
                root: webRoot, port: port, policy: browserHosts,
                config: { [weak self] in self?.browserConfig() ?? Data("{}".utf8) },
                upstream: { [weak self] in self?.state.withLock { $0.webSocketUpstream } },
                downloads: browserDownloads
            )
            guard state.withLock({ state -> Bool in
                guard state.browserToken == token else { return false }
                state.webServer = webServer
                state.webSocketUpstream = upstream
                return true
            }) else { return }
            try await webServer.start(onFailure: onFailure)
            guard let httpPort = webServer.port else { throw RemoteServerError.notRunning }
            let running = state.withLock { $0.browserToken == token }
            if running {
                // A browser can now send an app file, so clear what earlier hosts left. The
                // temporary directory can hold very many entries: nothing waits for this.
                let sweep = Task.detached(priority: .utility) { [uploadFolders] in uploadFolders.removeAbandoned() }
                state.withLock { $0.uploadSweep = sweep }
                setBrowserStatus(.running(pageURL: BrowserAccess.pageURL(port: httpPort)))
                await startNetworkAccess()
            } else {
                webServer.stop()
            }
        } catch {
            let message = (error as? RemoteServerError).flatMap { error -> String? in
                if case .listenerFailed(let message) = error { message } else { nil }
            } ?? error.localizedDescription
            browserAccessFailed(message, token: token)
        }
    }

    /// Stops the browser listeners started under `token` (if `stop()` has not already) and
    /// reports why.
    private func browserAccessFailed(_ message: String, token: UUID) {
        let current = state.withLock { $0.browserToken == token }
        guard current else { return }
        stopBrowserAccess()
        setBrowserStatus(.failed(message))
    }

    /// Cancels the browser listeners. Sessions that came over WebSocket end with the others in
    /// `stop()`.
    private func stopBrowserAccess() {
        stopNetworkAccess()
        setNetworkStatus(.off)
        let (webServer, webSocketListener) = state.withLock { state in
            defer {
                state.browserToken = nil
                state.webServer = nil
                state.webSocketListener = nil
                state.webSocketUpstream = nil
            }
            return (state.webServer, state.webSocketListener)
        }
        webServer?.stop()
        webSocketListener?.stateUpdateHandler = nil
        webSocketListener?.cancel()
    }

    /// The removal of abandoned upload folders that starting browser access began, for tests.
    var uploadSweep: Task<Void, Never>? { state.withLock { $0.uploadSweep } }

    /// The internal WebSocket listener's port while browser access runs, for tests.
    var webSocketListenerPort: UInt16? { state.withLock { $0.webSocketListener?.port?.rawValue } }

    /// The body of the page's `/config.json`.
    func browserConfig() -> Data {
        let versions = remoteProtocolVersions()
        let config = BrowserConfig(
            hostId: hostID, hostName: hostName,
            versions: .init(min: Int(versions.min), max: Int(versions.max)),
            streamSizes: browserVideo.sizes == .init() ? nil : browserVideo.sizes
        )
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(config)) ?? Data("{}".utf8)
    }

    private func setBrowserStatus(_ status: BrowserAccessStatus) {
        let changed = state.withLock { state in
            defer { state.browserStatus = status }
            return state.browserStatus != status
        }
        if changed { browserBroadcaster.send(status) }
    }

    // MARK: Browser access on the local network

    public var browserNetworkStatus: BrowserNetworkStatus { state.withLock { $0.networkStatus } }

    /// The local network status now, then every change.
    public func browserNetworkStatusUpdates() -> AsyncStream<BrowserNetworkStatus> { networkBroadcaster.stream() }

    /// Whether the page is to be served on the local network while browser access runs.
    public var allowsBrowserNetwork: Bool { state.withLock { $0.networkAllowed } }

    // MARK: Tailscale

    /// Whether machines on this Mac's Tailscale tailnet may connect: iPhones and iPads to the
    /// listener they use, browsers to the page over HTTPS while browser access runs.
    public var allowsTailscale: Bool { state.withLock { $0.tailscaleAllowed } }

    /// This Mac's tailnet addresses and MagicDNS name as last read: at `start()`, then every
    /// `networkRefreshInterval` while the server runs, whether Tailscale is allowed or not (so the
    /// app can say when it is not connected).
    public var tailnetNames: TailnetNames { state.withLock { $0.tailnet } }

    /// The tailnet names now, then every change.
    public func tailnetUpdates() -> AsyncStream<TailnetNames> { tailnetBroadcaster.stream() }

    /// Allows or stops connections from the tailnet, running or not. The listener iPhones use is
    /// replaced on the same port, and the page server on the network starts again (a certificate
    /// that does not name the MagicDNS name is made again, which `BrowserNetworkAccess` reports);
    /// connections that came over the tailnet end when it is turned off.
    public func setAllowsTailscale(_ allowed: Bool) {
        let changed = state.withLock { state -> Bool in
            defer { state.tailscaleAllowed = allowed }
            return state.tailscaleAllowed != allowed
        }
        guard changed else { return }
        if !allowed { closeTailnetSessions() }
        Task {
            await self.matchListenerToPermissions()
            await self.restartNetworkAccess()
        }
    }

    /// The rules for the listener iPhones and iPads use: the local network always, the tailnet
    /// while allowed.
    func companionReach() -> NetworkReach {
        let (allowsTailscale, tailnet) = state.withLock { ($0.tailscaleAllowed, $0.tailnet) }
        return NetworkReach.current(
            localHostName: localHostName, tailnet: tailnet, allowsLocalNetwork: true, allowsTailscale: allowsTailscale
        )
    }

    /// The rules for the page server on the network, under the permissions now.
    func networkReach() -> NetworkReach {
        let (allowsLocal, allowsTailscale, tailnet) = state.withLock { ($0.networkAllowed, $0.tailscaleAllowed, $0.tailnet) }
        return NetworkReach.current(
            localHostName: localHostName, tailnet: tailnet, allowsLocalNetwork: allowsLocal, allowsTailscale: allowsTailscale
        )
    }

    /// Ends the sessions of devices that connected from the tailnet.
    private func closeTailnetSessions() {
        let sessions = state.withLock { state in state.tailnetSessions.compactMap { state.sessions[$0] } }
        for session in sessions {
            Task { await session.close(reason: .serverStopping) }
        }
    }

    /// Reads the tailnet names now and every `networkRefreshInterval` until `stop()`.
    private func startTailnetMonitor() {
        let task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                await self.refreshTailnet()
                try? await Task.sleep(for: Self.networkRefreshInterval)
            }
        }
        let previous = state.withLock { state in
            defer { state.tailnetMonitor = task }
            return state.tailnetMonitor
        }
        previous?.cancel()
    }

    /// Looks the tailnet names up (see `TailnetNameResolver.refresh`) and publishes a change.
    @discardableResult
    func refreshTailnet() async -> TailnetNames {
        let names = await tailnetResolver.withLock { $0 }.refresh()
        let changed = state.withLock { state in
            defer { state.tailnet = names }
            return state.tailnet != names
        }
        if changed { tailnetBroadcaster.send(names) }
        return names
    }

    /// Replaces where tailnet names come from, for tests.
    func useTailnetResolver(_ resolver: TailnetNameResolver) {
        tailnetResolver.withLock { $0 = resolver }
    }

    /// Whether the listener iPhones use now accepts local peers only, for tests.
    var listenerAcceptsLocalOnly: Bool? { state.withLock { $0.listener == nil ? nil : $0.listenerAcceptsLocalOnly } }

    /// The port of the listener iPhones use, for tests.
    var listenerPort: UInt16? { state.withLock { $0.listener?.port?.rawValue } }

    // MARK: Debugging tools

    /// Whether paired browsers may call the tool runner's tools.
    public var allowsBrowserTools: Bool { state.withLock { $0.toolsAllowed } }

    /// Whether paired browsers are offered debugging tools now: there is a runner and they are
    /// allowed.
    public var offersBrowserTools: Bool { toolRunner != nil && allowsBrowserTools }

    /// Whether those tools can make and delete simulators and emulators.
    public var offersDeviceManagement: Bool { offersBrowserTools && toolRunner?.managesDevices == true }

    /// Allows or stops browser calls to the debugging tools, connected or not. A page asks which
    /// tools there are when it connects and again when a call is refused, so it hides its panel
    /// once they are off; a call already running finishes.
    public func setAllowsBrowserTools(_ allowed: Bool) {
        state.withLock { state in
            state.toolsAllowed = allowed
            if !allowed {
                state.replayAccess.revoke()
                state.replayAccess = SessionAccessGrant()
                state.simulatorAccess?.revoke()
                state.simulatorAccess = nil
                stopBrowserCaptures(clients: state.clients)
            }
        }
    }

    var replayAccess: SessionAccessGrant? {
        state.withLock { $0.toolsAllowed ? $0.replayAccess : nil }
    }

    var simulatorNetwork: (BrowserSimulatorNetwork, SessionAccessGrant)? {
        state.withLock { $0.simulatorAccess.map { (networkController, $0) } }
    }

    public func setAllowsSimulatorNetwork(_ allowed: Bool) {
        state.withLock { state in
            if allowed, deviceSessions != nil, state.toolsAllowed {
                if state.simulatorAccess == nil { state.simulatorAccess = SessionAccessGrant() }
            } else {
                state.simulatorAccess?.revoke()
                state.simulatorAccess = nil
            }
        }
    }

    // MARK: Network capture in the browser

    /// Whether paired browsers may use the runner's `network_*` tools: a second consent on top
    /// of `allowsBrowserTools`, off by default, because captured traffic shows credentials as
    /// the device's apps sent them.
    public var allowsBrowserNetworkCapture: Bool { browserCapture.allowed }
    var browserNetworkCaptureRefusal: String { browserCapture.refusal }

    /// Allows or stops browser use of network capture. Turning it off stops the captures
    /// browsers started; a capture started on the Mac keeps running.
    public func setAllowsBrowserNetworkCapture(_ allowed: Bool) {
        state.withLock { state in
            browserCapture.allowed = allowed
            if !allowed { stopBrowserCaptures(clients: state.clients) }
        }
    }

    func admitBrowserCaptureChange(on connection: UUID) -> BrowserNetworkCapture.Admission? {
        state.withLock { state in
            guard state.toolsAllowed, let id = state.established[connection],
                  let client = state.clients.first(where: { $0.id == id }) else { return nil }
            return browserCapture.admitChange(from: id, name: client.name)
        }
    }

    /// What a browser is told when it asks for capture while it is not allowed. By default it
    /// names the app's setting; a host without the app says how it is turned on there.
    public func setBrowserNetworkCaptureRefusal(_ message: String) {
        browserCapture.refusal = message
    }

    /// How long after a browser's last connection closes the captures it started are stopped,
    /// if it has not come back: long enough for a reload or a short drop. For tests.
    func setBrowserCaptureGrace(_ grace: Duration) {
        browserCapture.grace = grace
    }

    /// Whether a browser is offered the tool called `name` now.
    func offersToBrowser(_ name: String) -> Bool {
        !BrowserNetworkCapture.isNetworkTool(name) || allowsBrowserNetworkCapture
    }

    /// The calls `ids` of the browser `clientID` run on after their connection, which just closed.
    func callsOutlived(_ ids: Set<UUID>, of clientID: String) {
        outlived.withLock { calls in for id in ids { calls[id] = clientID } }
    }

    /// The call `id` returned. Does nothing when its connection was still open.
    func outlivedCallEnded(_ id: UUID) { _ = outlived.withLock { $0.removeValue(forKey: id) } }

    /// How many calls of `clientID` still run after their connections closed.
    func outlivedCalls(of clientID: String) -> Int { outlived.withLock { $0.values.count { $0 == clientID } } }

    /// Runs one browser call, which came on the connection `session`, on `runner`, refusing
    /// network tools while they are not allowed and noting the recordings and captures a browser
    /// starts and stops. `work` is the call's place in the device session it belongs to, on a Mac
    /// that keeps sessions: a recording or network capture it starts is then left to that session
    /// to clean up when it ends, and the network tools show only what was recorded since the
    /// session had the device to itself.
    func runBrowserTool(
        _ call: RemoteToolCall, session: UUID, work: SessionWorkTicket? = nil, on runner: any RemoteToolRunner,
        deletingFree: Bool = false, captureAdmission: BrowserNetworkCapture.Admission? = nil
    ) async throws -> RemoteToolOutput {
        if deletingFree {
            guard let deviceSessions, allowsBrowserTools, call.tool == "delete_simulator" else {
                throw RemoteToolRefusal("Device management is unavailable.")
            }
            do {
                return try await deviceSessions.withFreeDevice(call.deviceID, administrator: session) {
                    try await runner.call(call)
                }
            } catch SessionRefusal.notHeld {
                throw RemoteToolRefusal("The device is no longer free or cannot be deleted.")
            }
        }
        if let deviceSessions, DeviceSessions.managementTools.contains(call.tool) {
            guard allowsBrowserTools, await deviceSessions.mayManageDevices(session) else {
                throw RemoteToolRefusal("Device management is unavailable.")
            }
            if !call.deviceID.isEmpty, await deviceSessions.currentAccess(session, call.deviceID) == nil {
                throw RemoteToolRefusal("The device session changed.")
            }
        }
        var call = call
        if let work { call.sessionSince = work.since }
        if call.tool == "start_recording" || call.tool == "network_start" {
            call.startReceipt = RemoteStartReceipt()
        }
        let recording = call.tool == "start_recording" || call.tool == "stop_recording"
        if recording { try browserRecordings.beginOperation(on: call.deviceID) }
        defer { if recording { browserRecordings.endOperation(on: call.deviceID) } }
        let output: RemoteToolOutput
        do {
            output = try await browserRecordings.run(
                call, session: session, deviceSession: work?.sessionID, lookup: runner as? any RemoteRecordingLookup
            ) {
                try await browserCapture.run(call, deviceSession: work?.sessionID, admission: captureAdmission, on: runner) { update in
                    // A withdrawn preflight leaves the existing retry intact.
                    // A failed stop may need to follow an in-flight cleanup.
                    if let deviceSessions, let work {
                        await leaveCleanup(
                            after: call, in: work, to: deviceSessions, runner: runner, networkUpdate: update)
                    }
                }
            }
        } catch {
            // A start withdrawn with its session, or given up on, may still have started what it
            // asked for; if it did, it is the session's to clean up like any other.
            if let deviceSessions, let work, call.tool == "start_recording" {
                await leaveCleanup(after: call, in: work, to: deviceSessions, runner: runner)
            }
            throw error
        }
        if recording, let deviceSessions, let work, !output.isError || call.startReceipt?.confirmed?.movie != nil {
            await leaveCleanup(after: call, in: work, to: deviceSessions, runner: runner)
        }
        return output
    }

    /// Leaves the session of `work` to stop what `call` started on its device: a recording, which
    /// stays on the Mac, and a network capture.
    private func leaveCleanup(
        after call: RemoteToolCall, in work: SessionWorkTicket, to sessions: DeviceSessions,
        runner: any RemoteToolRunner, networkUpdate: BrowserNetworkCapture.CleanupUpdate? = nil
    ) async {
        let log = self.log
        switch call.tool {
        case "start_recording":
            let recordings = browserRecordings
            let stop = RemoteToolCall(
                clientID: call.clientID, clientName: call.clientName, deviceID: call.deviceID,
                tool: "stop_recording", argumentsJSON: "{}"
            )
            await sessions.leaveCleanup("recording", for: work) {
                try await recordings.stopLeftRunning(
                    on: stop.deviceID, by: work.sessionID, lookup: runner as? any RemoteRecordingLookup
                ) { movie in
                    var request = stop
                    request.recordingCleanup = movie
                    return try await runner.call(request)
                }
                log("Cleaned up after the recording a session started on a device.")
            }
        case "stop_recording":
            await sessions.removeCleanup("recording", for: work)
        case "network_start", "network_stop", "network_status", "network_requests":
            guard let networkUpdate else { return }
            let capture = browserCapture
            await sessions.updateNetworkCleanup(networkUpdate, for: work, capture: capture) {
                try await capture.endCapture(
                    on: call.deviceID, of: work.sessionID, clientID: call.clientID, name: call.clientName, runner: runner
                )
                log("Cleaned up after the network capture a session started on a device.")
            }
        default:
            break
        }
    }

    private func stopBrowserCaptures(clients: [PairedClient]) {
        guard let toolRunner else { return }
        browserCapture.stopAll(runner: toolRunner, clientName: { id in
            clients.first { $0.id == id }?.name ?? "Browser"
        }, log: log)
    }

    /// The runner a browser session's calls go to, or nil while tools are off.
    var browserToolRunner: (any RemoteToolRunner)? {
        allowsBrowserTools ? toolRunner : nil
    }

    /// Allows or stops serving the page over HTTPS on the local network, running or not. Stopping
    /// is immediate; starting happens in the background once browser access runs, and shows in
    /// `browserNetworkStatus`. Allowing it again after it failed tries again. While Tailscale is
    /// allowed the server keeps running for the tailnet, and only its page addresses change.
    public func setAllowsBrowserNetwork(_ allowed: Bool) {
        let tailscale = state.withLock { state -> Bool in
            state.networkAllowed = allowed
            return state.tailscaleAllowed
        }
        if allowed || tailscale {
            Task {
                await self.startNetworkAccess()
                await self.refreshBrowserNetworkNow()
            }
        } else {
            stopNetworkAccess()
            setNetworkStatus(.off)
        }
    }

    /// Stops the network page server and starts it again if anything still allows it, after a
    /// change that the running server cannot take (whether the system refuses routed peers).
    private func restartNetworkAccess() async {
        let wasOn = state.withLock { $0.networkToken != nil || $0.networkStatus != .off }
        if wasOn {
            stopNetworkAccess()
            setNetworkStatus(.off)
        }
        await startNetworkAccess()
    }

    /// Starts the network page server if the local network or Tailscale is allowed, browser access
    /// runs and it is not already starting or running.
    private func startNetworkAccess() async {
        let token = UUID()
        let proceed = state.withLock { state -> Bool in
            guard state.networkAllowed || state.tailscaleAllowed, state.networkToken == nil, state.webSocketUpstream != nil,
                  state.browserStatus.isRunning
            else {
                return false
            }
            state.networkToken = token
            return true
        }
        guard proceed else { return }
        setNetworkStatus(.starting)
        guard await startNetworkListener(token: token) else { return }
        let refresh = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: Self.networkRefreshInterval)
                guard let self, !Task.isCancelled else { return }
                await self.refreshNetworkAccess(token: token)
            }
        }
        let current = state.withLock { state -> Bool in
            guard state.networkToken == token else { return false }
            state.networkRefresh = refresh
            return true
        }
        if !current { refresh.cancel() }
    }

    /// Makes (or loads) the certificate for the Mac's names now and starts the HTTPS page server
    /// with it. Returns whether it runs; on failure the status says why.
    private func startNetworkListener(token: UUID) async -> Bool {
        if state.withLock({ $0.tailscaleAllowed }) { await refreshTailnet() }
        let reach = networkReach()
        let certificate: BrowserCertificate
        let tls: NWProtocolTLS.Options
        do {
            let (made, replaced) = try certificates.certificateNoting(for: reach.certificateNames)
            certificate = made
            if let replaced, replaced != made.fingerprint {
                state.withLock { $0.networkReplacedFingerprint = replaced }
            }
            tls = try BrowserAccess.tlsOptions(identity: certificate.identity())
        } catch {
            networkAccessFailed("The certificate could not be made: \(error.localizedDescription)", token: token)
            return false
        }
        let server = WebClientServer(
            root: webRoot, port: requestedNetworkPort,
            scope: .network(tls: tls, reach: { [weak self] in
                self?.networkReach() ?? NetworkReach(local: LocalNetworkNames(localHostName: nil, addresses: []), allowsLocalNetwork: false, allowsTailscale: false)
            }),
            policy: browserHosts,
            config: { [weak self] in self?.browserConfig() ?? Data("{}".utf8) },
            upstream: { [weak self] in self?.state.withLock { $0.webSocketUpstream } },
            downloads: browserDownloads
        )
        guard state.withLock({ state -> Bool in
            guard state.networkToken == token else { return false }
            state.networkServer = server
            state.networkCertificate = certificate
            return true
        }) else { return false }
        do {
            try await server.start { [weak self] message in self?.networkAccessFailed(message, token: token) }
        } catch {
            networkAccessFailed(Self.message(error), token: token)
            return false
        }
        guard let port = server.port, state.withLock({ $0.networkToken == token && $0.networkServer === server }) else {
            server.stop()
            return false
        }
        setNetworkStatus(.running(access(port: port, reach: reach, certificate: certificate)))
        return true
    }

    private func access(port: UInt16, reach: NetworkReach, certificate: BrowserCertificate) -> BrowserNetworkAccess {
        BrowserNetworkAccess(
            port: port, pageURLs: reach.pageURLs(port: port), tailnetPageURLs: reach.tailnetPageURLs(port: port),
            certificateFingerprint: certificate.fingerprint,
            replacedFingerprint: state.withLock { $0.networkReplacedFingerprint }
        )
    }

    /// Reads the Mac's names again: a renamed Mac, or a MagicDNS name the certificate does not
    /// name, gets a new certificate and the page server starts again with it; new addresses
    /// update the page URLs.
    private func refreshNetworkAccess(token: UUID) async {
        if state.withLock({ $0.tailscaleAllowed }) { await refreshTailnet() }
        let reach = networkReach()
        guard let running = state.withLock({ state -> (certificate: BrowserCertificate?, server: WebClientServer?)? in
            state.networkToken == token ? (state.networkCertificate, state.networkServer) : nil
        }) else { return }
        let (certificate, server) = running
        if let certificate, !Set(certificate.dnsNames).isSuperset(of: reach.certificateNames) {
            log("browser: the Mac's names changed; serving the page on the network with a new certificate")
            state.withLock { state in
                if state.networkToken == token, state.networkServer === server { state.networkServer = nil }
            }
            server?.stop()
            setNetworkStatus(.starting)
            _ = await startNetworkListener(token: token)
            return
        }
        guard let server, let port = server.port, let certificate, browserNetworkStatus.isRunning else { return }
        let updated = access(port: port, reach: reach, certificate: certificate)
        if state.withLock({ $0.networkToken == token }) { setNetworkStatus(.running(updated)) }
    }

    /// Stops the local network page server started under `token` (if nothing stopped it already)
    /// and reports why.
    private func networkAccessFailed(_ message: String, token: UUID) {
        let current = state.withLock { $0.networkToken == token }
        guard current else { return }
        stopNetworkAccess()
        setNetworkStatus(.failed(message))
    }

    /// Stops the local network page server and its refreshing. WebSockets relayed through it end
    /// with it.
    private func stopNetworkAccess() {
        let (server, refresh) = state.withLock { state in
            defer {
                state.networkToken = nil
                state.networkServer = nil
                state.networkCertificate = nil
                state.networkRefresh = nil
            }
            return (state.networkServer, state.networkRefresh)
        }
        refresh?.cancel()
        server?.stop()
    }

    private func setNetworkStatus(_ status: BrowserNetworkStatus) {
        let changed = state.withLock { state in
            defer { state.networkStatus = status }
            return state.networkStatus != status
        }
        if changed { networkBroadcaster.send(status) }
    }

    /// A listener error's own message, without the "could not start" wrapping.
    private static func message(_ error: any Error) -> String {
        (error as? RemoteServerError).flatMap { error -> String? in
            if case .listenerFailed(let message) = error { message } else { nil }
        } ?? error.localizedDescription
    }

    /// Reads the Mac's names again now instead of at the next refresh, for tests.
    func refreshBrowserNetworkNow() async {
        guard let token = state.withLock({ $0.networkToken }) else { return }
        await refreshNetworkAccess(token: token)
    }

    /// The certificate the local network page server uses, for tests.
    var browserNetworkCertificate: BrowserCertificate? { state.withLock { $0.networkCertificate } }

    /// The local network page server's port while it runs, for tests.
    var networkListenerPort: UInt16? { state.withLock { $0.networkServer?.port } }

    // MARK: Status

    private func updateRunningStatus() {
        state.withLock { state in
            guard let listener = state.listener, let port = listener.port?.rawValue else { return }
            let names = state.established.values.compactMap { id in state.clients.first { $0.id == id }?.name }.sorted()
            report(.running(port: port, connected: names), in: &state)
        }
    }

    private func setStatus(_ status: RemoteServerStatus) {
        state.withLock { state in report(status, in: &state) }
    }

    /// Sets the status and tells subscribers, under the state lock its caller holds. A status that
    /// depends on the listener is read and set under one lock: `stop()` in between would be
    /// overwritten, and the server would say for good that it still runs.
    private func report(_ status: RemoteServerStatus, in state: inout State) {
        guard state.status != status else { return }
        state.status = status
        statusBroadcaster.send(status)
    }

    /// Sets the pairing state and tells subscribers, under the state lock its caller holds, so
    /// they receive the states in the order they were set and the last one they receive is the
    /// state now. Sending only hands the value to each stream; no subscriber runs under the lock.
    private func publish(_ pairing: RemotePairingState, in state: inout State) {
        guard state.pairing != pairing else { return }
        state.pairing = pairing
        pairingBroadcaster.send(pairing)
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

final class OnceFlag: Sendable {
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
