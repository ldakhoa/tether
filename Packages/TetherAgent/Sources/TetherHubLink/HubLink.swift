import Foundation
import Synchronization
import TetherAgent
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
/// When the server keeps one person per device (`deviceSessions`), the link says so to the hub:
/// a hub that shows sessions then names the member of each pairing (every browser of one member
/// is one person), is told who holds each device (a person who paired at the Mac itself only as
/// "local", never by name), sets the grace period for the whole fleet, and lists its members
/// so that the sessions of a removed invite end. A hub from before sessions is told nothing about
/// them.
///
/// A pairing through the hub always belongs to the member the hub names, who must be in the
/// roster the hub sent last over the current link. A request that names nobody, or comes on a Mac
/// that does not keep sessions, is refused: the pairing would be someone at the Mac. The server
/// never stores a member's pairing; it forgets those of a member a new roster leaves out, and
/// `stop()` makes it forget them all.
///
/// On such a Mac the hub also sets the load limit and the agents' cap for the fleet, is told when
/// a device waits for its turn to start, and may end a member's session for them (the fleet
/// page's End). Give the link the `MacLoad` the sessions read, so the hub is told the same
/// readings this Mac decides by.
///
/// Automation-only hosts refuse pairing. On a shared host any member can get a code without
/// anyone at the Mac approving (`events()` reports who asked). What a paired browser may then do
/// is the server's business, as for any other browser. One code is open at a time: a member who
/// asks while another member's code is still fresh waits a few seconds for it to be used, then
/// is told to try again, rather than replacing it.
public final class HubLink: Sendable {
    /// The hub's origin, `https://fleet.example.com`, as the link reads the address it was given.
    public let hub: String

    fileprivate let server: RemoteControlServer
    private let agents: Agents?
    private let token: String
    private let desk: PairingDesk
    private let load: MacLoad?
    private let labPhones: LabPhones?
    private let components: Components?
    private let updates: Updates?

    /// How `tether update` may be started on a Mac that `tether serve` serves. The app has none:
    /// it updates itself.
    public enum Updates: Sendable, Equatable {
        /// Only at the Mac. The hub hears about it and gives out no device meanwhile.
        case local
        /// Also by the hub's administrators (`tether serve --hub-updates`).
        case fromHub
    }

    /// Lets the hub have this Mac install iOS runtimes and Android images
    /// (`tether serve --component-installs`). The Rust core runs a fixed list of commands and
    /// checks every value; without this the hub is told that the Mac allows none.
    public struct Components: Sendable, Equatable {
        /// Who may ask, as the option names them.
        public enum Installs: String, Sendable, CaseIterable { case administrators, bookings }
        public let installs: Installs
        public let acceptAndroidLicenses: Bool
        /// The daemon's state folder, whose devices count as Tether's own.
        public let stateDirectory: String

        public init(installs: Installs, acceptAndroidLicenses: Bool, stateDirectory: String) {
            self.installs = installs
            self.acceptAndroidLicenses = acceptAndroidLicenses
            self.stateDirectory = stateDirectory
        }
    }

    /// What fleet agents reach on this Mac once ``setAllowsAgents(_:)`` lets them.
    public struct Agents: Sendable {
        /// The agent server whose tools act on the devices.
        public let server: TetherAgentServer
        /// The folder where Tether keeps track of the devices agents hold, and their files: its
        /// own, never one a person uses. It keeps a device out while a build that was cut off
        /// may still go on, whatever else this Mac offers.
        public let leaseFolder: URL
        /// What the ports, the shell and the adb daemon of a held device need this Mac for; nil offers none.
        public let devicePorts: (any DevicePorts)?
        /// The only ports of a held device an agent may connect (`--fleet-agent-port-list`, such as
        /// `8081,3000-3999`); nil allows any.
        public let portList: String?
        /// The ports of this Mac's `localhost` that apps on its simulators reach in their sandbox
        /// (`--fleet-simulator-sandbox-ports`), an empty text for none; nil without a sandbox.
        public let sandboxPorts: String?

        /// - Parameter state: the state folder of the program that runs the link.
        public init(
            server: TetherAgentServer, state: URL, devicePorts: (any DevicePorts)? = nil, portList: String? = nil,
            sandboxPorts: String? = nil
        ) {
            self.sandboxPorts = sandboxPorts
            self.server = server
            self.portList = portList
            leaseFolder = state.appending(path: "Fleet/Lease Files", directoryHint: .isDirectory)
            self.devicePorts = devicePorts
        }
    }

    /// What an agent may use of this Mac for a device it holds, beside the device's tools. The
    /// Mac's owner turns each on by itself.
    public struct HoldExtras: OptionSet, Sendable {
        public let rawValue: Int
        public init(rawValue: Int) { self.rawValue = rawValue }

        /// Keep files for the held device on this Mac (`--fleet-agent-files`).
        public static let files = Self(rawValue: 1)
        /// Connect ports of the held device with the agent's machine (`--fleet-agent-ports`).
        public static let ports = Self(rawValue: 2)
        /// Use adb on the held emulator (`--fleet-agent-adb`). A shell can change anything on the
        /// device, so only a worker that deletes its device after one hold offers it.
        public static let adb = Self(rawValue: 8)
        /// Watch the screen of the held device live and touch it from a program of the agent's own
        /// (`--fleet-agent-screen`).
        public static let screen = Self(rawValue: 4)
    }

    /// What this Mac keeps between two starts for the hub.
    private let memory: Memory?

    /// What a Mac keeps between two starts so that its hub hears of everything: the events that
    /// did not reach the hub before Tether quit, which settings its owner ran it with, and the
    /// devices whose cleanup it gave up on.
    public struct Memory: Sendable, Equatable {
        /// A folder of the link's own.
        let folder: URL
        /// Each setting's value by the name of its option. Only the names of those that changed
        /// since the last connection leave the Mac, and the folder holds no value either.
        let settings: [String: String]

        /// - Parameter state: the state folder of the program that runs the link.
        public init(state: URL, settings: [String: String] = [:]) {
            folder = state.appending(path: "Fleet/Events", directoryHint: .isDirectory)
            self.settings = settings
        }
    }

    /// The registry the hub's screen previews are taken from, or nil when this Mac offers none.
    private let previews: DeviceRegistry?
    private let baseline: Baseline?
    private let creation: Creation?
    private let saving: FleetSave?

    /// The baseline this Mac's disposable device was made from, so that the hub can show it. The
    /// link also reports the baselines of the pool, from one worker of the pool at a time.
    public struct Baseline: Sendable, Equatable {
        /// The worker pool's folder. Only names, versions and states from it reach the hub.
        public let pool: String
        /// `name@version#digest`.
        public let pin: String

        public init(pool: String, pin: String) {
            self.pool = pool
            self.pin = pin
        }
    }

    /// The enrolled lab phones a Mac offers its hub's agents (`tether serve --lab-devices`).
    /// The Rust core reads the enrollment file in `stateDirectory`, checks the phones and cleans
    /// them after each hold. The device backends list only the enrolled phones
    /// (``enrolled(stateDirectory:)``), and the device sessions hold one as they hold a simulator.
    public struct LabPhones: Sendable {
        public let stateDirectory: String
        public let autoEnroll: Bool

        public init(stateDirectory: String, autoEnroll: Bool) {
            self.stateDirectory = stateDirectory
            self.autoEnroll = autoEnroll
        }

        /// The enrolled phones, read from the enrollment file now.
        public struct Enrolled: Sendable, Equatable {
            /// Hardware UDIDs of the enrolled iPhones and iPads.
            public var iOSUDIDs: Set<String> = []
            /// `adb` serials of the enrolled Android phones.
            public var androidSerials: Set<String> = []
            /// The IDs the device registry and the device sessions know the phones by.
            public var deviceIDs: Set<String> = []
            public init() {}
        }

        /// The enrolled phones of a state folder, read from its enrollment file now. None when
        /// the file cannot be read.
        public static func enrolled(stateDirectory: String) -> Enrolled {
            let read = ffiLabEnrolled(stateDir: stateDirectory)
            var enrolled = Enrolled()
            enrolled.iOSUDIDs = Set(read.iosUdids)
            enrolled.androidSerials = Set(read.androidSerials)
            enrolled.deviceIDs = Set(read.deviceIds)
            return enrolled
        }

        /// The lab of a state folder, held by this process until the returned lock is released.
        /// Throws, naming the process, when another host already offers the folder's phones.
        public static func lock(stateDirectory: String) throws -> Lock {
            do {
                return Lock(held: try ffiLabLock(stateDir: stateDirectory))
            } catch let error as FfiHubLinkError {
                throw HubLinkError(message: error.message)
            }
        }

        /// Keep it for as long as the host runs.
        public final class Lock: Sendable {
            fileprivate let held: FfiLabLock
            fileprivate init(held: FfiLabLock) { self.held = held }
        }
    }
    private let statement: MacStatement
    private let statuses = Broadcaster<HubLinkStatus>(delivery: .everyValue, replaysLatest: true, initial: .waitingForPage)
    private let eventBroadcaster = Broadcaster<HubLinkEvent>(delivery: .everyValue, replaysLatest: false)
    private let state = Mutex(State())

    private struct State: Sendable {
        var status: HubLinkStatus = .waitingForPage
        var started = false
        var stopped = false
        var agentAccess = AgentAccess(allowed: false, extras: [])
        var link: FfiHubLink?
        /// The page port `link` connects circuits to.
        var linkPort: UInt16?
        /// Whether the link stays when the page closes (`HubLink.outlivePage()`).
        var outlivesPage = false
        /// Which link `status_changed` calls are still listened to: a link replaced after the
        /// port changed reports `Stopped` late, and that is not this object's state.
        var generation = 0
        var connection = UUID()
        var tasks: [Task<Void, Never>] = []
        /// What tells the hub about the devices, and the task that feeds it.
        var deviceReports: (reports: HubLinkDeviceReports, task: Task<Void, Never>)?
        /// The closed link of a Mac that quits: it takes the last events.
        var left: FfiHubLink?
        /// The devices whose stop was told since then.
        var stoppedSince: Set<String> = []
        /// Events reported while there is no link yet, oldest first, at most
        /// `HubLink.pendingLimit`; the first link gets them in order.
        var pending: [PendingEvent] = []
        /// The memory pressure level last reported, `normal` included, which a new link starts
        /// with: an alert the hub raised over an earlier link clears only when it hears `normal`.
        var memoryLevel = "normal"
        /// The worker pool whose supervisor leaves its events for this Mac to take along.
        var eventPool: String?
    }

    private struct AgentAccess: Equatable {
        var allowed: Bool
        var extras: HoldExtras
    }

    struct PendingEvent: Sendable {
        let event: String
        var device: String?
        var reason: String?
        var count: UInt32?
        var at: Int64?
        var baseline: String?
        var counts: [String: UInt32] = [:]
        var trigger: String?

        var record: FfiHostEvent {
            FfiHostEvent(
                event: event, device: device, reason: reason, count: count, at: at, baseline: baseline, counts: counts,
                trigger: trigger
            )
        }
    }

    /// The most events kept before the first link exists.
    static let pendingLimit = 32

    /// What is wrong with `list` as the ports agents may use, or nil when it is right.
    public static func portListProblem(_ list: String) -> String? {
        TetherCoreFFI.portListProblem(text: list)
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

    /// Says beside `socket` that this Mac takes no local commands and lends its devices to the
    /// hub at `hub`, for `tether` and the MCP helper to tell whoever asks. False when the note
    /// could not be written.
    public static func noteLocalUseOff(socket: URL, hub: String) -> Bool {
        TetherCoreFFI.noteLocalUseOff(socketPath: socket.path, hub: hub)
    }

    /// Removes that note, if this process wrote it.
    public static func clearLocalUseOff(socket: URL) {
        TetherCoreFFI.clearLocalUseOff(socketPath: socket.path)
    }

    /// - Parameters:
    ///   - server: the remote control server whose browser endpoints the hub's circuits reach.
    ///   - hub: the hub's address, `https://…`, or `http://` with a loopback address.
    ///   - token: this Mac's host token, as `tether-hub host add` printed it. Never logged.
    ///   - load: the readings of this Mac's load the link reports; nil makes the link take its
    ///     own.
    ///   - agents: what fleet agents reach here; nil keeps them out.
    ///   - statement: what this Mac says about its devices: tags, service tiers, live views.
    ///   - components: what the hub may have this Mac install; nil allows nothing.
    ///   - updates: how Tether is updated on this Mac; nil when `tether update` does not.
    ///   - previews: the registry to take small stills of the devices' screens from when the hub
    ///     asks for one; nil offers none.
    ///   - baseline: what a disposable worker's device was made from; nil for any other Mac.
    ///   - creation: what a worker without a device yet may make for a booking; nil makes none.
    ///   - memory: what this Mac keeps for the hub between two starts; nil keeps nothing.
    ///   - saving: lets the holder of a disposable worker's device save it; nil lets nobody.
    /// - Throws: `HubLinkError` when the address cannot be used.
    public init(
        server: RemoteControlServer, hub: String, token: String, load: MacLoad? = nil, agents: Agents? = nil,
        labPhones: LabPhones? = nil, statement: MacStatement = MacStatement(),
        components: Components? = nil, updates: Updates? = nil, previews: DeviceRegistry? = nil,
        baseline: Baseline? = nil, creation: Creation? = nil, memory: Memory? = nil, saving: FleetSave? = nil
    ) throws {
        self.statement = statement
        self.hub = try Self.origin(of: hub)
        self.labPhones = labPhones
        self.components = components
        self.updates = updates
        self.previews = previews
        self.baseline = baseline
        self.creation = creation
        self.memory = memory
        self.saving = saving
        self.server = server
        self.agents = agents
        self.token = token
        self.load = load
        desk = PairingDesk(server: server)
    }

    /// The hub's word for a program on adb's port that is no adb server (`host_refused`).
    public static let adbServerRefusal = "adb-server"

    /// Tells the hub about every refusal in `updates`, a Mac's word on whether it refuses the
    /// program on adb's port, and when it is over. It ends with the updates or this link.
    public func followAdbServer(_ updates: AsyncStream<Bool>) -> Task<Void, Never> {
        Task { [weak self] in
            await Self.tellAdbServer(updates) { [weak self] event in
                guard let self else { return false }
                self.report(event: event, reason: Self.adbServerRefusal)
                return true
            }
        }
    }

    /// Calls `tell` with the event for every change in `updates`, until it returns false. A server
    /// that was never refused is no news.
    static func tellAdbServer(_ updates: AsyncStream<Bool>, tell: @Sendable (String) -> Bool) async {
        var told = false
        for await isRefused in updates where isRefused != told {
            guard tell(isRefused ? "host_refused" : "host_refusal_ended") else { return }
            told = isRefused
        }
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
        let sessions = server.deviceSessions
        var tasks = [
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
        ]
        tasks.append(contentsOf: HubLinkSystemReports.start(self))
        if let capacity = agents?.server.registry.capacity {
            // A device the Mac does not offer changes no list, but it takes a place.
            tasks.append(Task { [weak self] in
                for await _ in capacity.updates() {
                    guard let self else { return }
                    self.state.withLock { $0.link }?.devicesChanged()
                }
            })
        }
        if let sessions {
            let deviceReports = HubLinkDeviceReports.start(self, sessions: sessions)
            let ended = state.withLock { state -> Bool in
                if !state.stopped { state.deviceReports = deviceReports }
                return state.stopped
            }
            if ended { deviceReports.task.cancel() }
            tasks.append(Task { [weak self] in
                for await _ in await sessions.updates() {
                    guard let self else { return }
                    self.state.withLock { $0.link }?.devicesChanged()
                }
            })
            tasks.append(Task { [weak self] in
                for await _ in await sessions.startWaitUpdates() {
                    guard let self else { return }
                    self.state.withLock { $0.link }?.devicesChanged()
                }
            })
            // Nothing says when starts begin or stop waiting for memory, and the hub keeps requests
            // in its queue by what this Mac told it last.
            tasks.append(Task { [weak self] in
                var told = false
                while !Task.isCancelled {
                    let isShort = await sessions.isShortOfMemory
                    if isShort != told {
                        told = isShort
                        guard let self else { return }
                        self.state.withLock { $0.link }?.devicesChanged()
                    }
                    try? await Task.sleep(for: .seconds(5))
                }
            })
        }
        let stopped = state.withLock { state -> Bool in
            state.tasks = tasks
            return state.stopped
        }
        if stopped { tasks.forEach { $0.cancel() } }
    }

    /// Closes the link and returns once the hub has been told, so it shows this Mac as not
    /// connected at once. The server forgets the pairings made through the hub and closes a code
    /// opened for a member; pairings made at the Mac stay. The object cannot be started again.
    public func stop() async {
        await close(leaving: false)
    }

    /// Does what `stop()` does, for a Mac that quits: what happens to its devices until
    /// ``keepEvents(within:)`` is still taken down. A link without a ``Memory`` just stops.
    public func leave() async {
        await close(leaving: memory != nil)
    }

    /// Keeps the link when the browser endpoints close from now on, for a disposable worker: they
    /// close before its device is deleted, and the hub still has to hear how that went. Nobody
    /// reaches the page through the hub any more. The link ends with `stop()` or `leave()`.
    public func outlivePage() {
        state.withLock { $0.outlivesPage = true }
    }

    /// How long a quitting Mac waits for its disk.
    public static let keepWait: Duration = .milliseconds(250)

    /// Writes the events that did not reach the hub to this Mac's private file, once its last
    /// device is shut down after ``leave()``: they go to the hub, with their own times, when the
    /// Mac connects again. Takes little more than `within`, and nothing waits for it but the quit.
    public func keepEvents(within: Duration = keepWait) async {
        let (link, deviceReports) = state.withLock { ($0.left, $0.deviceReports) }
        guard let link else { return }
        if let deviceReports {
            // The stream ends, and with it the task, after the reports it holds.
            await server.deviceSessions?.endReports()
            await deviceReports.task.value
            deviceReports.reports.leave()
        }
        _ = await link.keepEvents(timeoutMs: Self.milliseconds(within))
    }

    /// Writes down as well that Tether shut `devices` down for its owner because it quits. Those
    /// whose stop is told already are left out. It may come before ``keepEvents(within:)``, which
    /// waits for every session to end, or after it.
    public func keepStops(of devices: [String], within: Duration = keepWait) async {
        let (link, untold) = state.withLock { state in
            (state.left, devices.filter { !state.stoppedSince.contains($0) })
        }
        guard let link, !untold.isEmpty else { return }
        for device in untold { report(event: "stopped", device: device, reason: DeviceStopReason.person.rawValue) }
        _ = await link.keepEvents(timeoutMs: Self.milliseconds(within))
    }

    private func close(leaving: Bool) async {
        let (link, tasks) = state.withLock { state -> (FfiHubLink?, [Task<Void, Never>]) in
            state.stopped = true
            state.generation += 1
            var tasks = state.tasks
            if leaving, let link = state.link {
                state.left = link
            } else if state.left == nil {
                if let deviceReports = state.deviceReports { tasks.append(deviceReports.task) }
                state.deviceReports = nil
            }
            defer {
                state.link = nil
                state.tasks = []
            }
            return (state.link, tasks)
        }
        tasks.forEach { $0.cancel() }
        await link?.stop()
        // At once, too: the system may end the program before its devices are shut down.
        if leaving { _ = await link?.keepEvents(timeoutMs: Self.milliseconds(Self.keepWait)) }
        server.forgetMemberPairings()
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

    /// Tells the hub that something happened on this Mac, such as `warmed` or
    /// `cleanup_unconfirmed`, about device `device`, with a short code `reason` and a number
    /// `count`, at `at` in seconds since 1970, or now, and the `name@version` of a `baseline`. A
    /// hub that takes such reports gets it as soon as the link is up; the link keeps a bounded
    /// number while it is down, and a hub from before such reports gets none. Never blocks.
    public func report(
        event: String, device: String? = nil, reason: String? = nil, count: UInt32? = nil, at: Int64? = nil,
        baseline: String? = nil, counts: [String: UInt32] = [:], trigger: String? = nil
    ) {
        let reported = PendingEvent(
            event: event, device: device, reason: reason, count: count, at: at, baseline: baseline, counts: counts,
            trigger: trigger
        )
        let link = state.withLock { state -> FfiHubLink? in
            if let link = state.link { return link }
            if let link = state.left {
                if event == "stopped", let device { state.stoppedSince.insert(device) }
                return link
            }
            if !state.stopped {
                state.pending.append(reported)
                if state.pending.count > Self.pendingLimit { state.pending.removeFirst() }
            }
            return nil
        }
        link?.reportEvent(event: reported.record)
    }

    /// Also tells the hub what the supervisor of the worker pool at `pool` leaves there for it:
    /// the supervisor has no link of its own. One worker of the pool does it at a time.
    public func carryEvents(ofPool pool: URL) {
        let path = pool.path(percentEncoded: false)
        let link = state.withLock { state -> FfiHubLink? in
            state.eventPool = path
            return state.link
        }
        link?.carryPoolEvents(pool: path)
    }

    /// Reports memory pressure level `level` (`normal`, `warning` or `critical`).
    func memoryLevelChanged(_ level: String) {
        state.withLock { $0.memoryLevel = level }
        report(event: "worker_pressure", reason: level)
    }

    /// Waits at most `within` until the events reported so far went to the hub, so that a Mac
    /// about to leave still says how it ended. Returns at once when there is no link or the hub
    /// takes no events.
    @discardableResult
    public func flushEvents(within: Duration) async -> Bool {
        guard let link = state.withLock({ $0.link }) else { return true }
        return await link.flushEvents(timeoutMs: Self.milliseconds(within))
    }

    private static func milliseconds(_ duration: Duration) -> UInt32 {
        UInt32(clamping: duration.components.seconds * 1000 + duration.components.attoseconds / 1_000_000_000_000_000)
    }

    /// Lets fleet agents in, or keeps them out. A change joins the hub again, which ends the
    /// holds of the link before.
    public func setAllowsAgents(_ allowed: Bool, extras: HoldExtras = []) {
        guard agents != nil, server.deviceSessions != nil else { return }
        join(allowing: AgentAccess(allowed: allowed, extras: allowed ? extras : []))
    }

    fileprivate func isCurrent(generation: Int) -> Bool {
        state.withLock { $0.generation == generation && !$0.stopped }
    }

    fileprivate var offersManagement: Bool { server.offersDeviceManagement }

    fileprivate func forgetPairings(ofMembersNotIn members: Set<String>) {
        server.forgetMemberPairings(notIn: members)
    }

    func membershipCheck(generation: Int) -> @Sendable () -> Bool {
        let connection = state.withLock { $0.connection }
        return { [weak self] in
            self?.state.withLock { state in
                guard case .connected = state.status else { return false }
                return !state.stopped && state.generation == generation && state.connection == connection
            } ?? false
        }
    }

    fileprivate func permitsAgent(generation: Int) -> Bool {
        state.withLock { $0.agentAccess.allowed && $0.generation == generation && !$0.stopped }
    }

    private func join(port requestedPort: UInt16? = nil, allowing access: AgentAccess? = nil) {
        let replaced = state.withLock { state -> (FfiHubLink?, Int, UInt16, AgentAccess)? in
            guard !state.stopped else { return nil }
            if let access {
                guard access != state.agentAccess else { return nil }
                state.agentAccess = access
            } else if state.link != nil, state.linkPort == requestedPort { return nil }
            guard let port = requestedPort ?? state.linkPort else { return nil }
            state.generation += 1
            state.linkPort = port
            defer { state.link = nil }
            return (state.link, state.generation, port, state.agentAccess)
        }
        guard let (previous, generation, port, access) = replaced else { return }
        if let previous { Task { await previous.stop() } }
        let host = LinkHost(
            owner: self, generation: generation, desk: desk, sessions: server.deviceSessions, registry: agents?.server.registry,
            labPhones: labPhones != nil, statement: statement, previews: previews
        )
        // The same for the whole life of the sessions, unlike the counts.
        let startSeconds = server.deviceSessions.map { UInt64(clamping: Int($0.startLimit.rounded(.up))) } ?? 360
        do {
            let link = try FfiHubLink.start(
                config: FfiHubLinkConfig(
                    hub: hub, token: token, pagePort: port, sessions: server.deviceSessions != nil,
                    leaseFolder: agents?.leaseFolder.path, leaseFiles: access.extras.contains(.files),
                    leaseAdb: access.extras.contains(.adb),
                    leasePortList: agents?.portList,
                    sandboxPortList: agents?.sandboxPorts,
                    keepFreeDisk: (agents?.server.registry ?? previews)?.disk?.minimum,
                    labStateDir: labPhones?.stateDirectory, labAutoEnroll: labPhones?.autoEnroll ?? false,
                    serviceTiers: statement.acceptedTiers.map(\.rawValue).sorted(), watching: statement.allowsWatching,
                    startSeconds: startSeconds,
                    componentInstalls: components?.installs.rawValue,
                    acceptAndroidLicenses: components?.acceptAndroidLicenses ?? false,
                    componentStateDir: components?.stateDirectory,
                    reportsUpdates: updates != nil, hubUpdates: updates == .fromHub,
                    baselinePool: baseline?.pool, baselinePin: baseline?.pin, saving: access.allowed ? saving?.rules : nil,
                    creation: access.allowed ? creation?.rules : nil,
                    memoryFolder: memoryFolder(), settings: settings(with: access), androidTiers: statement.emulatorTiers
                ),
                host: host,
                load: load?.watch,
                agents: access.allowed ? agents?.server.core : nil,
                ports: access.extras.contains(.ports) ? agents?.devicePorts.map(DevicePortsBridge.init) : nil,
                shell: access.allowed ? agents?.devicePorts.map(DevicePortsBridge.init) : nil,
                maker: access.allowed ? creation.map { DeviceMakerBridge($0.maker) } : nil,
                screens: access.extras.contains(.screen)
                    ? agents.map { DeviceScreensBridge(server: server, registry: $0.server.registry) } : nil,
                saver: saving.flatMap { saving in server.deviceSessions.map { DeviceSaverBridge(saving, sessions: $0) } }
            )
            let (kept, pending, eventPool) = state.withLock { state -> (Bool, [PendingEvent], String?) in
                guard state.generation == generation, !state.stopped else { return (false, [], nil) }
                state.link = link
                state.linkPort = port
                var pending = state.pending
                state.pending = []
                // A new link starts with the level, normal too, unless the pending reports hold
                // it; the link itself repeats it on each reconnection.
                if !pending.contains(where: { $0.event == "worker_pressure" }) {
                    pending.append(PendingEvent(event: "worker_pressure", device: nil, reason: state.memoryLevel, count: nil))
                }
                return (true, pending, state.eventPool)
            }
            if let eventPool { link.carryPoolEvents(pool: eventPool) }
            for event in pending {
                link.reportEvent(event: event.record)
            }
            if !kept { Task { await link.stop() } }
        } catch let error as FfiHubLinkError {
            setStatus(.failed(error.message), generation: generation)
        } catch {
            setStatus(.failed(error.localizedDescription), generation: generation)
        }
    }

    /// The folder of the link's memory, whose own parent exists: the core makes only the last one.
    private func memoryFolder() -> String? {
        guard let folder = memory?.folder else { return nil }
        try? FileManager.default.createDirectory(
            at: folder.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700]
        )
        return folder.path(percentEncoded: false)
    }

    /// The owner's settings, with what agents may use now under the names of its options.
    private func settings(with access: AgentAccess) -> [FfiHubSetting] {
        guard var settings = memory?.settings else { return [] }
        for (name, isOn) in [
            ("fleet-agent-access", access.allowed), ("fleet-agent-files", access.extras.contains(.files)),
            ("fleet-agent-ports", access.extras.contains(.ports)), ("fleet-agent-screen", access.extras.contains(.screen)),
            ("fleet-agent-adb", access.extras.contains(.adb)),
        ] { settings[name] = isOn ? "on" : "off" }
        return settings.sorted { $0.key < $1.key }.map { FfiHubSetting(name: $0.key, value: $0.value) }
    }

    private func leave(then status: HubLinkStatus) {
        let left = state.withLock { state -> (link: FfiHubLink?, stays: Bool) in
            guard !state.outlivesPage || state.link == nil else { return (nil, true) }
            guard !state.stopped else { return (nil, false) }
            state.generation += 1
            defer {
                state.link = nil
                state.linkPort = nil
            }
            return (state.link, false)
        }
        guard !left.stays else { return }
        if let link = left.link { Task { await link.stop() } }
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
            // Mint identity on entry so checks captured before the first
            // welcome or between connections can never become valid later.
            if case .connected = status { state.connection = UUID() }
            state.status = status
            return true
        }
        if changed { statuses.send(status) }
    }
}

/// Why a hub link cannot be made.
public struct HubLinkError: LocalizedError, Equatable, Sendable {
    public let message: String
    public init(message: String) { self.message = message }
    public var errorDescription: String? { message }
}

extension FfiHubLinkError {
    var message: String {
        switch self {
        case .Refused(let message): message
        }
    }
}

/// What the core's connector calls on this Mac. Holds its `HubLink` weakly: the link holds the
/// connector, which holds this.
final class LinkHost: FfiHubLinkHost {
    private weak let owner: HubLink?
    private let generation: Int
    private let desk: PairingDesk
    private let sessions: DeviceSessions?
    private let registry: DeviceRegistry?
    private let videos: FlowVideos?
    private let networks: FlowNetworks?
    /// Whether this Mac offers enrolled lab phones: the device backends then list those phones
    /// only, and agents may hold them.
    private let labPhones: Bool
    private let statement: MacStatement
    /// Stills of the devices' screens, on a Mac that offers them.
    private let previews: ScreenPreviews?
    /// Each held device as it was listed last, for one that leaves the list while its hold goes on.
    private let heldDevices = Mutex<[String: DeviceDescriptor]>([:])

    init(
        owner: HubLink, generation: Int, desk: PairingDesk, sessions: DeviceSessions?, registry: DeviceRegistry?,
        labPhones: Bool = false, statement: MacStatement = MacStatement(), previews: DeviceRegistry? = nil
    ) {
        self.statement = statement
        if let previews, let sessions {
            self.previews = ScreenPreviews(sessions: sessions, registry: previews) { await desk.devices() }
        } else {
            self.previews = nil
        }
        self.labPhones = labPhones
        self.owner = owner
        self.generation = generation
        self.desk = desk
        self.sessions = sessions
        self.registry = registry
        if let registry, let sessions {
            videos = FlowVideos(registry: registry, sessions: sessions)
            networks = FlowNetworks(registry: registry, sessions: sessions, server: owner.server)
        } else {
            videos = nil
            networks = nil
        }
    }

    /// Said to a hub that asks for a pairing without naming the member it is for.
    static let unnamedMember = "The hub did not say which member is asking. Update the hub, then try again."
    /// Said when the member is not in the roster the hub sent last over this link, or none came.
    static let notAMember = "This Mac does not list you among the fleet's members yet. Try again in a moment."
    /// Said on a Mac that does not keep one person per device: it has no roster to hold a
    /// member's pairing to.
    static let noSessions = "This Mac pairs browsers only at the Mac."

    func startPairing(requester: String, member: FfiFleetMember?) async throws -> String {
        guard sessions?.fleetAgentsOnly != true else {
            throw FfiHubLinkError.Refused(message: "This Mac is reserved for Fleet automation.")
        }
        // Shown at the Mac's terminal: no control characters (escape sequences) from the hub.
        let requester = HubSessionReport.printable(requester, limit: 120)
        // The connection this request came on: a code is opened only while it lasts.
        let linked: @Sendable () -> Bool
        if let owner { linked = owner.membershipCheck(generation: generation) } else { linked = { false } }
        do {
            let member = try await pairingMember(member)
            // Asked again when the request's turn comes: it may have waited behind other members,
            // and the hub may have dropped this one meanwhile.
            let code = try await desk.open(member: member) { [sessions] in
                guard linked() else { return false }
                return await sessions?.isCurrentMember(member.id) == true
            }
            owner?.report(.pairingStarted(requester: requester))
            return code
        } catch {
            let reason = error.localizedDescription
            owner?.report(.pairingRefused(requester: requester, reason: reason))
            throw FfiHubLinkError.Refused(message: reason)
        }
    }

    /// Who a pairing through the hub is for. A pairing without a member would be someone at this
    /// Mac, who may manage devices, is not held to the hub's roster and outlasts the link, so the
    /// Mac refuses a request that names nobody, comes on a Mac without sessions, or names someone
    /// the roster the hub sent last over this link does not list.
    private func pairingMember(_ named: FfiFleetMember?) async throws -> FleetMember {
        guard let sessions else { throw HubLinkError(message: Self.noSessions) }
        guard let member = HubSessionReport.member(id: named?.id, name: named?.name) else {
            throw HubLinkError(message: Self.unnamedMember)
        }
        guard await sessions.isCurrentMember(member.id) else { throw HubLinkError(message: Self.notAMember) }
        return member
    }

    func screenPreviews() -> Bool { previews != nil }

    func screenPreview(device: String) async -> Data? {
        guard let previews, owner?.isCurrent(generation: generation) == true else { return nil }
        return await previews.take(device)
    }

    func rescan() async {
        await desk.rescan()
    }

    func runtimes() async -> FfiRuntimeInventory? {
        hubRuntimes(await desk.catalogs())
    }

    func capacity() async -> FfiMacCapacity? {
        await sessions?.capacityReport().map(FfiMacCapacity.init)
    }

    func devices() async -> [FfiHubDevice] {
        let devices = await desk.devices()
        let inventory = await sessions?.fleetInventory()
        if inventory?.retiring == true { return [] }
        let held = inventory?.held ?? []
        let waits = await sessions?.startWaits() ?? [:]
        let byDevice = Dictionary(held.map { ($0.deviceID, $0) }, uniquingKeysWith: { first, _ in first })
        return await withStoppedDevices(devices, held: Set(byDevice.keys)).map { device in
            hubDevice(
                device,
                session: byDevice[device.id.rawValue].map { Self.summary(HubSessionReport($0)) },
                start: waits[device.id.rawValue].map {
                    FfiHubStartWait(reason: $0.reason.rawValue, until: Int64($0.until.timeIntervalSince1970.rounded(.up)))
                },
                cleanup: inventory?.unavailable[device.id.rawValue],
                singleUse: singleUse(),
                tags: statement.tags(of: device.kind)
            )
        }
    }

    /// `devices`, and those that left the list because they stopped by themselves during a hold.
    /// The hub ends the hold of a device that is not listed, and the agent would read that instead
    /// of what happened.
    private func withStoppedDevices(_ devices: [DeviceDescriptor], held: Set<String>) async -> [DeviceDescriptor] {
        let stopped = await sessions?.stoppedDevices() ?? []
        let listed = Dictionary(devices.map { ($0.id.rawValue, $0) }, uniquingKeysWith: { first, _ in first })
        return devices + heldDevices.withLock { last -> [DeviceDescriptor] in
            last = last.filter { held.contains($0.key) }
            for id in held { if let device = listed[id] { last[id] = device } }
            return stopped.sorted().compactMap { id in
                guard listed[id] == nil, var device = last[id] else { return nil }
                device.state = .unavailable
                device.unavailabilityReason = "The device stopped by itself."
                return device
            }
        }
    }

    /// The words the core knows a stopped device by, for a refusal that says so.
    private static func inCoreWords(_ refusal: String) -> String {
        refusal == SessionWording.deviceStopped ? deviceStoppedSentence() : refusal
    }

    func sessionGrace(seconds: UInt64) async {
        await sessions?.setGrace(TimeInterval(seconds))
    }

    func disconnectGrace(seconds: UInt64) async {
        await sessions?.setDisconnectGrace(TimeInterval(seconds))
    }

    func agentAccess(device: String, owner: String, request: FfiAgentRequest) async -> FfiAgentAccess {
        let current: @Sendable () -> Bool = { [weak link = self.owner, generation] in
            !Task.isCancelled && link?.permitsAgent(generation: generation) == true
        }
        guard let sessions, current() else {
            return .refused(message: "Device sessions are unavailable.")
        }
        if request == .verifyBooted || request == .verifyShutdown {
            // Local proofs require the agent registry's exact device, not a
            // browser inventory or the last state reported to the hub.
            let timer = FleetLocalProofTimer()
            let expected: DeviceState = request == .verifyBooted ? .booted : .shutdown
            guard let registry, let registered = await registry.virtualDeviceCheck(device, state: expected) else {
                return .refused(message: "Local device unavailable.")
            }
            timer.mark(.registry)
            let permitted: @Sendable () -> Bool = { current() && registered() }
            guard permitted(), await sessions.renewAgent(device, owner: owner, current: permitted) == nil else {
                return .refused(message: "Local device unavailable.")
            }
            timer.mark(.renewed)
            guard permitted() else { return .refused(message: "Local device unavailable.") }
            return .granted
        }
        if request == .renew {
            if let refusal = await sessions.renewAgent(device, owner: owner, current: current) {
                return .refused(message: Self.inCoreWords(refusal))
            }
            guard current() else { return .refused(message: "Fleet agent access ended.") }
            return .granted
        }
        // A real device is listed here only when it is an enrolled lab phone; the Rust core
        // asks for one only after its lab check, under its own alias.
        let labPhones = self.labPhones
        let gone = await sessions.stoppedDevices().contains(device)
        guard await desk.devices().contains(where: {
            $0.id.rawValue == device && ($0.kind == .simulator || $0.kind == .emulator || (labPhones && $0.kind == .physical))
        }) || gone, current() else {
            return .refused(message: labPhones ? "The device is not available." : "No such virtual device.")
        }
        let answer: FleetAgentAccess
        let starting = request == .beginFlowStart || request == .beginFlowRestart
        if starting {
            answer = await sessions.beginFlowStart(
                device, owner: owner, restart: request == .beginFlowRestart, current: current
            )
        } else {
            answer = await sessions.claimAgent(device, owner: owner, current: current)
        }
        if !current() {
            if starting, answer == .granted { await sessions.endStart(device, owner: owner) }
            await releaseAgent(device: device, owner: owner)
            return .refused(message: "Fleet agent access ended.")
        }
        switch answer {
        case .granted: return .granted
        case .refused(let message): return .refused(message: Self.inCoreWords(message))
        case .load: return .load
        case .anotherStarting: return .anotherStarting
        case .lowMemory: return .lowMemory
        case .capacity: return .capacity
        case .limit(let reason): return .limit(reason: reason.rawValue)
        }
    }

    func beginAgentStart(device: String, owner: String) async -> FfiStartAnswer {
        guard let sessions else { return .refused(sentence: "Device sessions are unavailable.") }
        if sessions.fleetAgentsOnly {
            // A remote MCP boot on a dedicated worker uses the same immediate
            // permit as a flow. Local and browser starts remain disabled. A
            // running device is being restarted, which a flow asks for as such.
            let request: FfiAgentRequest = await sessions.isRunning(device) ? .beginFlowRestart : .beginFlowStart
            switch await agentAccess(device: device, owner: owner, request: request) {
            case .granted: return .go(note: nil)
            case .refused(let reason): return .refused(sentence: reason)
            case .capacity: return .refused(sentence: "The Mac has reached its agent device limit.")
            case .anotherStarting: return .refused(sentence: "Another device is waiting or starting on the Mac.")
            case .lowMemory: return .refused(sentence: StartLimit.pressure.refusal)
            case .load: return .refused(sentence: "The Mac is above its load limit.")
            case .limit(let reason):
                return .refused(sentence: StartLimit(rawValue: reason)?.refusal ?? "The Mac has no place for another device.")
            }
        }
        let current: @Sendable () -> Bool = { [weak link = self.owner, generation] in
            !Task.isCancelled && link?.permitsAgent(generation: generation) == true
        }
        switch await sessions.beginStart(device, by: .agent, owner: owner, current: current) {
        case .refused(let sentence): return .refused(sentence: Self.inCoreWords(sentence))
        case .go(let note):
            guard current() else {
                await sessions.endStart(device, owner: owner)
                return .refused(sentence: "Fleet agent access ended.")
            }
            return .go(note: note)
        }
    }

    func agentStartRefusal(device: String, owner: String, restart: Bool) async -> String? {
        guard let sessions else { return "Device sessions are unavailable." }
        return await sessions.agentStartRefusal(device, owner: owner, restart: restart).map(Self.inCoreWords)
    }

    func endAgentStart(device: String, owner: String) async {
        await sessions?.endStart(device, owner: owner)
    }

    func releaseAgent(device: String, owner: String) async {
        await videos?.discard(owner: owner)
        await sessions?.agentDone(device, agent: .agent(name: owner))
    }

    func restoreAfterHold(device: String, owner: String, restore: FfiHoldRestore) async -> Bool {
        await sessions?.cleanUp(device, afterHoldOf: owner, kind: restore.kind()) { try await Self.run(restore) } ?? false
    }

    func restoreLeftover(device: String, restore: FfiHoldRestore) async {
        await sessions?.cleanUpLeftovers(on: device, kind: restore.kind()) { try await Self.run(restore) }
    }

    private static func run(_ restore: FfiHoldRestore) async throws {
        guard await restore.run() else {
            throw DeviceError.operationFailed("The device is not back the way it was before the hold.")
        }
    }

    /// Whether the device sessions are done with `device`: nobody holds it and the cleanup of
    /// its last session finished (no drain, late call or failed cleanup). The Rust core cleans a
    /// lab phone only after that.
    func deviceSettled(device: String) async -> Bool {
        guard let sessions else { return true }
        let inventory = await sessions.fleetInventory()
        if inventory.held.contains(where: { $0.deviceID == device }) { return false }
        return await !sessions.devicesWithUnfinishedCleanup.contains(device)
    }

    func flowVideo(device: String, owner: String, request: FfiFlowVideoRequest) async -> FfiFlowVideoResult {
        guard let videos, self.owner?.permitsAgent(generation: generation) == true else { return .unavailable }
        let result = await videos.handle(device: device, owner: owner, request: request)
        guard !Task.isCancelled, self.owner?.permitsAgent(generation: generation) == true else {
            await videos.discard(owner: owner)
            return .unavailable
        }
        return result
    }

    func flowNetwork(device: String, owner: String, request: FfiFlowNetworkRequest) async -> FfiFlowNetworkState? {
        guard let networks, self.owner?.permitsAgent(generation: generation) == true else { return nil }
        let request: FlowNetworks.Request = switch request {
        case .check: .check
        case .offline: .offline
        case .online: .online
        }
        guard let state = await networks.handle(device: device, owner: owner, request: request),
              self.owner?.permitsAgent(generation: generation) == true else { return nil }
        return FfiFlowNetworkState(wasOffline: state.wasOffline, offline: state.offline)
    }

    func agentsOnly() -> Bool { sessions?.fleetAgentsOnly == true }
    func singleUse() -> Bool { sessions?.fleetSingleUse == true }
    func managesDevices() -> Bool { sessions?.fleetAgentsOnly != true && owner?.offersManagement == true }

    func members(ids: [String], administrators: [String], confirm: Bool) async {
        guard let owner, owner.isCurrent(generation: generation) else { return }
        await sessions?.endSessions(ofMembersNotIn: Set(ids), administrators: Set(administrators),
                                    requiresConfirmation: confirm, current: owner.membershipCheck(generation: generation))
        // A member the hub no longer lists left the fleet: their browsers' pairings go too. Only a
        // roster does this, never a lost connection.
        guard owner.isCurrent(generation: generation) else { return }
        owner.forgetPairings(ofMembersNotIn: Set(ids))
    }

    func confirmedSessions(sessions rows: [FfiConfirmedSession]) async {
        guard let owner, owner.isCurrent(generation: generation), !Task.isCancelled else { return }
        let snapshot = Set(rows.map {
            ConfirmedMemberSession(device: $0.device, member: $0.member, session: $0.session)
        })
        await sessions?.confirmMemberSessions(snapshot, current: owner.membershipCheck(generation: generation))
    }

    func asksAboutUnwantedDevices() -> Bool { sessions != nil }

    func unwantedDevices(devices: [String]) async {
        guard let owner, owner.isCurrent(generation: generation), !Task.isCancelled else { return }
        await sessions?.setUnwantedAtHub(Set(devices))
    }

    func admission(loadLimitPercent: UInt32?, agentDevices: UInt32?) async {
        guard let sessions else { return }
        await sessions.setLoadLimit(loadLimitPercent.map(Int.init))
        await sessions.setFleetAgentDevices(agentDevices.map(Int.init))
    }

    func transferSession(memberId: String, name: String, deviceId: String, sessionId: String, replacement: String) async -> String? {
        guard let sessions, let owner, let next = UUID(uuidString: replacement) else { return "Device sessions are unavailable." }
        return await sessions.transferSession(
            deviceId, sessionID: sessionId, to: .member(id: memberId, name: name), replacement: next,
            current: owner.membershipCheck(generation: generation)
        )
    }

    func endSession(memberId: String, deviceId: String, sessionId: String?, administrator: Bool) async -> String? {
        guard let sessions else { return "This Mac does not keep one person per device." }
        // Old hubs can only name a device. The same member may already have
        // opened a successor by the time that request arrives.
        guard let owner, let sessionId else { return "Refresh Fleet or end this session from the device." }
        return await sessions.endSession(
            ofMember: memberId, deviceId, sessionID: sessionId, administrator: administrator,
            current: owner.membershipCheck(generation: generation)
        )
    }

    private static func summary(_ report: HubSessionReport) -> FfiHubSession {
        let holder: FfiHubHolder = switch report.holder {
        case .member(let id, let name): .member(member: FfiFleetMember(id: id, name: name))
        case .local: .local
        case .agent: .agent
        }
        return FfiHubSession(id: report.sessionID, installation: report.installation,
                             installationEvent: report.installationEvent, holder: holder,
                             since: report.since, waitingUntil: report.waitingUntil)
    }

    func statusChanged(status: FfiHubLinkStatus) {
        owner?.linkStatusChanged(status, generation: generation)
    }
}

func hubRuntimes(_ catalogs: [BackendCatalog]) -> FfiRuntimeInventory? {
    guard !catalogs.isEmpty else { return nil }
    let devices = CreatableDevices(catalogs)
    let platforms = Set(catalogs.flatMap { $0.catalog.templates.map(\.platform) })
    let supported = Set(devices.models.map(\.platform))
    let missing = platforms.subtracting(supported).map { $0 == .android ? "Android" : $0.rawValue }.sorted()
    return FfiRuntimeInventory(available: devices.runtimes.map(\.name), missing: missing)
}

/// What the hub is told about `device`: what the fleet page shows and finds it by. Its model, and
/// why it is unavailable only while it is, are left out when the Mac knows none.
func hubDevice(
    _ device: DeviceDescriptor, session: FfiHubSession?, start: FfiHubStartWait?,
    cleanup: String? = nil, singleUse: Bool = false, tags: [String] = []
) -> FfiHubDevice {
    var device = device
    if let cleanup {
        device.state = .unavailable
        device.unavailabilityReason = cleanup
    }
    let reason = device.unavailabilityReason?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    return FfiHubDevice(
        id: device.id.rawValue, name: device.name, kind: device.kind.rawValue,
        platform: device.platform.rawValue,
        osVersion: device.osVersion.isEmpty ? nil : device.osVersion,
        serviceTier: device.isSlim && device.state == .booted ? device.serviceTier?.name.rawValue ?? "reduced" : nil,
        workerImage: singleUse
            ? device.runtimeID.flatMap { workerImage($0, kind: device.kind, platform: device.platform) } : nil,
        capabilities: device.kind == .physical ? 0 : device.inventoryCapabilities?.rawValue ?? 0,
        state: device.state.rawValue,
        session: session,
        start: start,
        model: device.modelName.isEmpty ? nil : device.modelName,
        unavailableReason: device.state == .unavailable && !reason.isEmpty ? reason : nil,
        tags: tags,
        facts: device.facts.map(FfiDeviceFacts.init) ?? FfiDeviceFacts()
    )
}

extension FfiDeviceFacts {
    init(_ facts: DeviceFacts) {
        self.init(
            deviceType: facts.deviceType, maker: facts.maker, form: facts.form?.rawValue,
            architectures: facts.architectures, renderer: facts.renderer, metal: facts.metal)
    }
}

/// A public runtime identifier for a disposable device. Keep SDK roots, names
/// of custom images and paths out of the report. The hub checks this again.
func workerImage(_ id: String, kind: DeviceKind, platform: DevicePlatform) -> String? {
    func version(_ part: Substring) -> Bool {
        (1...3).contains(part.utf8.count) && part.utf8.allSatisfy { (48...57).contains($0) }
    }
    switch (kind, platform) {
    case (.simulator, .iOS), (.simulator, .iPadOS):
        let prefix = "com.apple.CoreSimulator.SimRuntime.iOS-"
        guard id.hasPrefix(prefix) else { return nil }
        let parts = id.dropFirst(prefix.count).split(separator: "-", omittingEmptySubsequences: false)
        return (2...3).contains(parts.count) && parts.allSatisfy(version) ? id : nil
    case (.emulator, .android):
        let parts = id.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 5, parts[0] == "system-images", parts[4].isEmpty,
              parts[1].hasPrefix("android-"), version(parts[1].dropFirst("android-".count)),
              ["default", "google_apis", "google_apis_playstore", "aosp_atd", "google_atd"].contains(parts[2]),
              ["arm64-v8a", "x86_64", "x86", "armeabi-v7a"].contains(parts[3]) else { return nil }
        return parts[1...3].joined(separator: ".")
    default:
        return nil
    }
}

/// Readings of this Mac's processor and memory use, taken every few seconds while the object
/// lives: what device sessions decide by when the Mac is too busy, and what a fleet hub link
/// reports.
public final class MacLoad: Sendable {
    fileprivate let watch: FfiLoadWatch

    public init() {
        watch = FfiLoadWatch.start()
    }

    /// The latest reading, if one was taken in the last 15 seconds.
    public func latest() -> SessionLoad? {
        watch.latest().map { SessionLoad(cpuPercent: $0.cpuPercent, memoryPercent: $0.memoryPercent) }
    }
}
