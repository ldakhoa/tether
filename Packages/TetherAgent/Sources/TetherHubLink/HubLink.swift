import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI
import TetherRemoteHost

/// The state of a Mac's link to a fleet hub.
public enum HubLinkStatus: Sendable, Equatable {
    /// Waiting for the remote control server's browser endpoints, which the hub's circuits reach.
    case waitingForPage
    /// Opening the link, the first time or again.
    case connecting
    /// The hub took this Mac, under this id and the name the hub shows for it.
    case connected(hostID: String, hostName: String)
    /// The hub refused this Mac: an unknown or removed token, a version it does not speak, or
    /// another Mac using the same token. `reason` says what to do. The link tries again only
    /// after `retryIn`, which is minutes.
    case refused(reason: String, retryIn: Duration)
    /// The link failed or dropped, for `reason`; it tries again after `retryIn`.
    case disconnected(reason: String, retryIn: Duration)
    /// The link cannot run at all (the address or token cannot be used, or the browser endpoints
    /// failed); `reason` says why. Nothing is retried.
    case failed(String)
    /// `stop()` was called.
    case stopped
}

/// Something that happened on the link that the person at the Mac should hear about. Never a
/// pairing code.
public enum HubLinkEvent: Sendable, Equatable {
    /// A member of the hub was given a pairing code for one browser. `requester` names the
    /// member and the browser, as the hub reports them: "Test team (Chrome on Mac)".
    case pairingStarted(requester: String)
    /// A member asked for a pairing code and did not get one, for `reason` (the sentence they
    /// were shown too).
    case pairingRefused(requester: String, reason: String)
}

/// Joins a `RemoteControlServer` to a fleet hub, so the hub's members see this Mac's devices and
/// open them in the hub's own browser page.
///
/// The hub reaches the server's browser endpoints (`/config.json`, `/ws`, `/downloads/`) on this
/// Mac's loopback interface, so the server must be made with a `browserPort`; it needs no built
/// page (`webAPIOnly` is enough). The link follows the server's browser status: it waits while
/// the endpoints are not running and dials again when their port changes.
///
/// Joining is consent: any member of the hub can ask for a pairing code, and gets one without
/// anyone at the Mac approving (`events()` reports who asked). What a paired browser may then do
/// is the server's business, as for any other browser. One code is open at a time: a member who
/// asks while another member's code is still fresh waits a few seconds for it to be used, then
/// is told to try again, rather than replacing it.
public final class HubLink: Sendable {
    /// The hub's origin, `https://fleet.example.com`, as the link reads the address it was given.
    public let hub: String

    private let server: RemoteControlServer
    private let token: String
    private let desk: PairingDesk
    private let statuses = Broadcaster<HubLinkStatus>(delivery: .everyValue, replaysLatest: true, initial: .waitingForPage)
    private let eventBroadcaster = Broadcaster<HubLinkEvent>(delivery: .everyValue, replaysLatest: false)
    private let state = Mutex(State())

    private struct State: Sendable {
        var status: HubLinkStatus = .waitingForPage
        var started = false
        var stopped = false
        var link: FfiHubLink?
        /// The page port `link` connects circuits to.
        var linkPort: UInt16?
        /// Which link `status_changed` calls are still listened to: a link replaced after the
        /// port changed reports `Stopped` late, and that is not this object's state.
        var generation = 0
        var tasks: [Task<Void, Never>] = []
    }

    /// Reads the hub address as the link will, and returns the hub's origin or throws an error
    /// whose description says what is wrong (for checking options before anything starts).
    public static func origin(of address: String) throws -> String {
        do {
            return try hubOrigin(address: address)
        } catch let error as FfiHubLinkError {
            throw HubLinkError(message: error.message)
        }
    }

    /// - Parameters:
    ///   - server: the remote control server whose browser endpoints the hub's circuits reach.
    ///   - hub: the hub's address, `https://…`, or `http://` with a loopback address.
    ///   - token: this Mac's host token, as `tether-hub host add` printed it. Never logged.
    /// - Throws: `HubLinkError` when the address cannot be used.
    public init(server: RemoteControlServer, hub: String, token: String) throws {
        self.hub = try Self.origin(of: hub)
        self.server = server
        self.token = token
        desk = PairingDesk(server: server)
    }

    /// The link's state now.
    public var status: HubLinkStatus { state.withLock { $0.status } }

    /// The state now, then every change.
    public func statusUpdates() -> AsyncStream<HubLinkStatus> { statuses.stream() }

    /// Pairings asked for through the hub, from now on.
    public func events() -> AsyncStream<HubLinkEvent> { eventBroadcaster.stream() }

    /// Starts following the server's browser endpoints and joins the hub once they run. Calling
    /// it again does nothing.
    public func start() {
        let begin = state.withLock { state -> Bool in
            guard !state.started, !state.stopped else { return false }
            state.started = true
            return true
        }
        guard begin else { return }
        let browser = server.browserStatusUpdates()
        let devices = server.deviceUpdates()
        let pairing = server.pairingUpdates()
        let tasks = [
            Task { [weak self] in
                for await status in browser {
                    guard let self else { return }
                    self.browserChanged(status)
                }
            },
            Task { [weak self] in
                for await _ in devices {
                    guard let self else { return }
                    self.state.withLock { $0.link }?.devicesChanged()
                }
            },
            Task { [desk] in
                for await pairing in pairing { await desk.note(pairing) }
            },
        ]
        let stopped = state.withLock { state -> Bool in
            state.tasks = tasks
            return state.stopped
        }
        if stopped { tasks.forEach { $0.cancel() } }
    }

    /// Closes the link and returns once the hub has been told, so it shows this Mac as not
    /// connected at once. The object cannot be started again.
    public func stop() async {
        let (link, tasks) = state.withLock { state -> (FfiHubLink?, [Task<Void, Never>]) in
            state.stopped = true
            state.generation += 1
            defer {
                state.link = nil
                state.tasks = []
            }
            return (state.link, state.tasks)
        }
        tasks.forEach { $0.cancel() }
        await link?.stop()
        setStatus(.stopped)
        statuses.finish()
        eventBroadcaster.finish()
    }

    // MARK: Following the browser endpoints

    private func browserChanged(_ status: BrowserAccessStatus) {
        switch status {
        case .running(let page):
            guard let port = page.port.flatMap(UInt16.init(exactly:)), port != 0 else { return }
            join(port: port)
        case .off, .starting:
            leave(then: .waitingForPage)
        case .failed(let message):
            leave(then: .failed(message))
        }
    }

    private func join(port: UInt16) {
        let replaced = state.withLock { state -> (FfiHubLink?, Int)? in
            guard !state.stopped else { return nil }
            // Already joined through this port: nothing to do.
            if state.link != nil, state.linkPort == port { return nil }
            state.generation += 1
            defer {
                state.link = nil
                state.linkPort = nil
            }
            return (state.link, state.generation)
        }
        guard let (previous, generation) = replaced else { return }
        if let previous { Task { await previous.stop() } }
        let host = LinkHost(owner: self, generation: generation, desk: desk)
        do {
            let link = try FfiHubLink.start(
                config: FfiHubLinkConfig(hub: hub, token: token, pagePort: port), host: host
            )
            let kept = state.withLock { state -> Bool in
                guard state.generation == generation, !state.stopped else { return false }
                state.link = link
                state.linkPort = port
                return true
            }
            if !kept { Task { await link.stop() } }
        } catch let error as FfiHubLinkError {
            setStatus(.failed(error.message), generation: generation)
        } catch {
            setStatus(.failed(error.localizedDescription), generation: generation)
        }
    }

    private func leave(then status: HubLinkStatus) {
        let link = state.withLock { state -> FfiHubLink? in
            guard !state.stopped else { return nil }
            state.generation += 1
            defer {
                state.link = nil
                state.linkPort = nil
            }
            return state.link
        }
        if let link { Task { await link.stop() } }
        setStatus(status)
    }

    // MARK: Reporting

    fileprivate func linkStatusChanged(_ status: FfiHubLinkStatus, generation: Int) {
        let mapped: HubLinkStatus
        switch status {
        case .connecting: mapped = .connecting
        case .connected(let hostID, let hostName): mapped = .connected(hostID: hostID, hostName: hostName)
        case .refused(let reason, let retryIn): mapped = .refused(reason: reason, retryIn: .seconds(retryIn))
        case .disconnected(let reason, let retryIn): mapped = .disconnected(reason: reason, retryIn: .seconds(retryIn))
        // Only `stop()` or `leave` stops a link, and they report what follows themselves.
        case .stopped: return
        }
        setStatus(mapped, generation: generation)
    }

    fileprivate func report(_ event: HubLinkEvent) {
        eventBroadcaster.send(event)
    }

    private func setStatus(_ status: HubLinkStatus, generation: Int? = nil) {
        let changed = state.withLock { state -> Bool in
            if let generation, generation != state.generation { return false }
            if state.stopped, status != .stopped { return false }
            guard state.status != status else { return false }
            state.status = status
            return true
        }
        if changed { statuses.send(status) }
    }
}

/// Why a hub link cannot be made.
public struct HubLinkError: LocalizedError, Equatable, Sendable {
    public let message: String
    public var errorDescription: String? { message }
}

extension FfiHubLinkError {
    fileprivate var message: String {
        switch self {
        case .Refused(let message): message
        }
    }
}

/// What the core's connector calls on this Mac. Holds its `HubLink` weakly: the link holds the
/// connector, which holds this.
private final class LinkHost: FfiHubLinkHost {
    private weak let owner: HubLink?
    private let generation: Int
    private let desk: PairingDesk

    init(owner: HubLink, generation: Int, desk: PairingDesk) {
        self.owner = owner
        self.generation = generation
        self.desk = desk
    }

    func startPairing(requester: String) async throws -> String {
        // Shown at the Mac's terminal: no control characters (escape sequences) from the hub.
        let requester = String(String.UnicodeScalarView(
            requester.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.prefix(120)
        ))
        do {
            let code = try await desk.open()
            owner?.report(.pairingStarted(requester: requester))
            return code
        } catch {
            let reason = error.localizedDescription
            owner?.report(.pairingRefused(requester: requester, reason: reason))
            throw FfiHubLinkError.Refused(message: reason)
        }
    }

    func devices() async -> [FfiHubDevice] {
        await desk.devices().map { device in
            FfiHubDevice(
                id: device.id.rawValue, name: device.name, kind: device.kind.rawValue,
                platform: device.platform.rawValue,
                osVersion: device.osVersion.isEmpty ? nil : device.osVersion,
                state: device.state.rawValue
            )
        }
    }

    func statusChanged(status: FfiHubLinkStatus) {
        owner?.linkStatusChanged(status, generation: generation)
    }
}
