import Foundation
import TetherCore
package import TetherCoreFFI
public import TetherLookin
public import TetherPrompts
public import TetherWebInspector

/// The MCP server agents connect to, implemented by Tether's Rust core. It listens on a Unix
/// socket; each connection is an independent MCP session, so several agents can work at once.
///
/// ```swift
/// let server = TetherAgentServer(registry: registry, approvals: dialogApprovals, serverVersion: "1.0")
/// try await server.start()
/// for await activity in server.activity() { … }
/// ```
///
/// Unless another host owns the socket, creation records "server off" in `<socket>.state`
/// so `tether-mcp` can tell agents the server is off instead of waiting for it. A host that is
/// about to start it sets ``Options/startsListening``, and agents wait. Releasing the server
/// stops it.
public final class TetherAgentServer: AgentServer {
    /// Settings with defaults. New settings are added here, so existing code keeps compiling.
    public struct Options: Sendable {
        /// How long an approval question waits for an answer before the call gives up.
        public var approvalTimeout: Duration
        /// Where `save_screenshot` writes when the agent gives no path. Nil: `~/Pictures/Tether`.
        public var screenshotsFolder: URL?
        /// Where `download_app_data` writes when the agent gives no destination. Nil: `~/Downloads`.
        public var downloadsFolder: URL?
        /// The `xcodebuild` that `build_and_run` and `list_schemes` run. Nil: `/usr/bin/xcodebuild`.
        public var xcodebuildURL: URL?
        /// Where builds keep their derived data. Nil: `~/Library/Caches/dev.tether.Tether/Builds`.
        public var derivedDataFolder: URL?
        /// Where `write_app_file` keeps the copy of a file it replaces and `read_app_file` saves
        /// files that are not text. Nil: `~/Library/Caches/dev.tether.Tether`.
        public var cachesFolder: URL?
        /// The `build_history` tool's store, shared with the app's Build tab. Nil:
        /// `~/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl`.
        public var buildHistoryStore: URL?
        /// Where visual reviews are stored. Defaults to the running build's Review tab folder.
        public var reviewsFolder: URL?
        /// Presents an agent's `request_review` in Tether's mirror window. Nil when headless.
        public var reviews: (any ReviewHostProvider)?
        /// Serves the `lookin_*` view inspection tools: pass the app's one shared `LookinClient`
        /// (LookinServer accepts a single client per app). Nil: the tools are not offered.
        public var lookin: (any LookinService)?
        /// Serves the `network_*` tools: pass the app's one shared `NetworkCaptureService`, so
        /// what an agent captures shows in the window's Network tab and the other way round.
        /// Nil: the tools are not offered.
        public var network: (any NetworkCaptureService)?
        /// Serves `get_alert` and `handle_alert`: the recognizer reads each iOS family device's
        /// accessibility tree for permission prompts and alerts, and answers them by tapping a
        /// button. Nil: the tools are not offered.
        public var prompts: PromptRecognizer?
        /// Serves the `*_webview*` tools that list and read web views (Safari tabs and inspectable
        /// app web views) on booted simulators, and run JavaScript in them after approval. Nil:
        /// the tools are not offered.
        public var webInspector: (any WebInspectorService)?
        /// How long `get_webview_console` waits after attaching, so the page can replay what it
        /// logged before.
        package var webConsoleSettle: Duration = .milliseconds(300)
        /// Serves `select_device`, `start_mirroring`, `stop_mirroring`, `reconnect_mirroring` and
        /// `remove_device_from_list`, which change what the app's window shows. Nil: the tools are
        /// not offered.
        public var window: (any AgentWindowControl)?
        /// Serves `get_tether_settings`, `set_tether_setting` and `export_diagnostics`: the app's
        /// own settings and its diagnostics zip. Offered headless too. Nil: the tools are not
        /// offered.
        public var app: (any AgentAppControl)?
        /// Serves `start_browser_pairing`: remote control in a web browser, turned on for the run
        /// and paired with a fresh code. Offered headless too. Nil: the tool is not offered.
        public var browser: (any AgentBrowserControl)?
        /// The device sessions of a remote control that keeps one person per device: every agent
        /// is one holder, its calls on a device a person holds are refused, and `release_device`
        /// is offered. Nil: agents are not held to sessions.
        public var deviceHolds: (any AgentDeviceHolds)?
        /// Whether something that is no device session uses a device now: a browser that shows it,
        /// a recording. `tether shutdown --all` leaves such a device running.
        public var deviceInUse: @Sendable (DeviceID) async -> Bool = { _ in false }
        /// Tether runs headless (`tether headless`): the server's instructions tell agents that
        /// nobody sees a mirror and ask them to show the person screenshots of the steps that
        /// matter. The window tools are not offered then, whatever `window` is.
        public var headless: Bool
        /// The longest one command on a device may take, in seconds. Nil: only the tools' own limits.
        public var commandTimeout: TimeInterval?
        /// Runs before an agent's input, app launch or link reaches a device's screen, so a
        /// locked device is unlocked first or the person is asked to (`DeviceAutomation`). Reading
        /// the screen passes it by. Nil: tools act on whatever the screen shows.
        public var screenGate: (any ScreenGate)?
        /// Serves `unlock_device`: unlocks a real iPhone or iPad with a passcode kept on this Mac,
        /// or one typed at the terminal of the `tether` command. Nil: the tool hands the unlock to
        /// the person, as `request_user` does.
        public var unlock: (any DeviceUnlockProvider)?
        /// Which iOS Simulator apps may send tap goals and button labels to Jev.
        /// Read at request time so the host can revoke permission on open sessions.
        public var jevScope: @Sendable () -> JevScope
        /// Optional OpenCode Console key, fetched only for an authorized request.
        public var jevAPIKey: @Sendable () async throws -> String?
        /// Where the ids of the temporary simulators agents made are kept (`create_simulator` with
        /// `temporary`), so that the next launch deletes what a crash left. Tests pass a scratch
        /// file.
        public var temporarySimulators: TemporarySimulatorRecord
        /// Offer `run_goal` to Claude Code, Codex and Gemini in Antigravity from the start (see
        /// ``RunGoalSetting``); change it later with ``TetherAgentServer/setRunGoalEnabled(_:)``.
        public var runGoal: Bool
        /// The `run_goal` overrides file. Nil:
        /// `~/Library/Application Support/dev.tether.Tether/run-goal.json`.
        public var runGoalConfig: URL?
        /// The host calls ``TetherAgentServer/start()`` as soon as it is ready. Until then
        /// `<socket>.state` says that the server is starting, so an agent that connects meanwhile
        /// waits for it. A failed start, or `stop()` before one, records "server off".
        public var startsListening = false

        public init(
            approvalTimeout: Duration = .seconds(120),
            screenshotsFolder: URL? = nil,
            downloadsFolder: URL? = nil,
            xcodebuildURL: URL? = nil,
            derivedDataFolder: URL? = nil,
            cachesFolder: URL? = nil,
            lookin: (any LookinService)? = nil,
            network: (any NetworkCaptureService)? = nil,
            prompts: PromptRecognizer? = nil,
            webInspector: (any WebInspectorService)? = nil,
            window: (any AgentWindowControl)? = nil,
            app: (any AgentAppControl)? = nil,
            browser: (any AgentBrowserControl)? = nil,
            deviceHolds: (any AgentDeviceHolds)? = nil,
            headless: Bool = false,
            screenGate: (any ScreenGate)? = nil,
            unlock: (any DeviceUnlockProvider)? = nil,
            jevScope: @escaping @Sendable () -> JevScope = {
                JevScope(legacyBundleID: ProcessInfo.processInfo.environment["TETHER_JEV_BUNDLE_ID"])
            },
            jevAPIKey: @escaping @Sendable () async throws -> String? = { nil },
            temporarySimulators: TemporarySimulatorRecord = .standard,
            buildHistoryStore: URL? = nil,
            reviewsFolder: URL? = nil,
            reviews: (any ReviewHostProvider)? = nil,
            runGoal: Bool = false,
            runGoalConfig: URL? = nil
        ) {
            self.approvalTimeout = approvalTimeout
            self.screenshotsFolder = screenshotsFolder
            self.downloadsFolder = downloadsFolder
            self.xcodebuildURL = xcodebuildURL
            self.derivedDataFolder = derivedDataFolder
            self.cachesFolder = cachesFolder
            self.lookin = lookin
            self.network = network
            self.prompts = prompts
            self.webInspector = webInspector
            self.window = window
            self.app = app
            self.browser = browser
            self.deviceHolds = deviceHolds
            self.headless = headless
            self.screenGate = screenGate
            self.unlock = unlock
            self.jevScope = jevScope
            self.jevAPIKey = jevAPIKey
            self.temporarySimulators = temporarySimulators
            self.buildHistoryStore = buildHistoryStore
            self.reviewsFolder = reviewsFolder
            self.reviews = reviews
            self.runGoal = runGoal
            self.runGoalConfig = runGoalConfig
        }
    }

    public let socketURL: URL
    package let core: FfiAgentServer
    package let registry: DeviceRegistry
    private let observer: ObserverAdapter
    private let recording: (any RecordingService)?
    private let network: (any NetworkCaptureService)?

    /// - Parameters:
    ///   - registry: Where devices and their sessions come from.
    ///   - approvals: Asked before `install_app`, `uninstall_app`, `open_url`,
    ///     `download_app_data`, `build_and_run`, `lookin_modify_view`, `network_start` and `evaluate_webview_js` run. Cancelling its task withdraws the question.
    ///     An ``AttendanceAwareApprovalProvider`` may say nobody is there instead of refusing.
    ///   - handoff: Asked when an agent calls `request_user`. Nil, or an
    ///     ``AttendanceAwareHandoffProvider`` with nobody there: the caller's own terminal is asked
    ///     if it has one, and otherwise the tool reports that nobody is here to take over.
    ///   - recording: Serves `start_recording` and `stop_recording`. Nil: they report that
    ///     recording is unavailable.
    ///   - rollingBuffer: Serves the opt-in rolling frame buffer tools.
    ///   - inputObserver: Receives agent input timing and coordinates for capture timelines.
    ///   - socketURL: The Unix socket to listen on, at most 103 bytes long.
    ///   - serverVersion: Reported to agents in the MCP `initialize` result.
    public init(
        registry: DeviceRegistry,
        approvals: any ApprovalProvider,
        handoff: (any HandoffProvider)? = nil,
        recording: (any RecordingService)? = nil,
        rollingBuffer: (any RollingBufferService)? = nil,
        inputObserver: AgentInputObserver? = nil,
        socketURL: URL = Tether.mcpSocketURL,
        serverVersion: String,
        options: Options = Options()
    ) {
        let observer = ObserverAdapter()
        let config = FfiServerConfig(
            socketPath: socketURL.filePath,
            serverVersion: serverVersion,
            approvalTimeout: options.approvalTimeout.timeInterval,
            screenshotsFolder: options.screenshotsFolder?.filePath,
            downloadsFolder: options.downloadsFolder?.filePath,
            xcodebuildPath: options.xcodebuildURL?.filePath,
            derivedDataRoot: options.derivedDataFolder?.filePath,
            cachesFolder: options.cachesFolder?.filePath,
            headless: options.headless,
            commandTimeout: options.commandTimeout,
            buildHistoryStore: options.buildHistoryStore?.filePath,
            reviewsFolder: (options.reviewsFolder ?? Tether.identity.reviewsDirectory()).filePath,
            runGoal: options.runGoal,
            runGoalConfig: options.runGoalConfig?.filePath,
            startsListening: options.startsListening
        )
        self.socketURL = socketURL
        self.registry = registry
        self.observer = observer
        self.recording = recording
        self.network = options.network
        self.core = FfiAgentServer(
            config: config,
            devices: RegistryDeviceHost(
                registry: registry, gate: options.screenGate, temporary: options.temporarySimulators,
                jevScope: options.jevScope, jevAPIKey: options.jevAPIKey, inputObserver: inputObserver,
                holds: options.deviceHolds, isBusy: options.deviceInUse
            ),
            approvals: ApprovalAdapter(approvals),
            handoff: handoff.map(HandoffAdapter.init),
            unlock: options.unlock.map(UnlockAdapter.init),
            recording: recording.map { RecordingAdapter($0, registry: registry) },
            rollingBuffer: rollingBuffer.map(RollingBufferAdapter.init),
            observer: observer,
            lookin: options.lookin.map(LookinAdapter.init),
            network: options.network.map { NetworkAdapter($0, registry: registry) },
            prompts: options.prompts.map { PromptsAdapter($0, registry: registry) },
            webInspector: options.webInspector.map {
                WebInspectorAdapter($0, consoleSettle: options.webConsoleSettle, registry: registry)
            },
            // Headless, there is no window for these tools to change.
            window: options.headless ? nil : options.window.map(WindowAdapter.init),
            // Settings and diagnostics exist headless too.
            app: options.app.map(AppAdapter.init),
            // Remote control in a browser is for a Mac nobody sits at, so headless too.
            browser: options.browser.map(BrowserAdapter.init),
            // What an agent leaves running on a device a session holds is stopped with the same
            // services when the agents' session there ends.
            holds: options.deviceHolds.map {
                DeviceHoldsAdapter($0, recording: recording, network: options.network, buffers: rollingBuffer)
            },
            // Visual review requests: Tether's window, or headless (`tether serve`) a paired browser
            // or the daemon's terminal.
            reviews: options.reviews.map(ReviewHostAdapter.init)
        )
    }

    public var status: AgentServerStatus { AgentServerStatus(core.status()) }

    /// Starts listening. Does nothing when already running. Throws `TetherAgentServerError`
    /// when the socket cannot be created; `status` becomes `.failed`.
    public func start() async throws {
        do {
            // Observe confirmed replacements before the first request can be
            // accepted, even when the app's device list has not refreshed yet.
            await registry.observeLifecycle(self)
            try await core.start()
        } catch let error as FfiServerError {
            throw TetherAgentServerError(error)
        }
    }

    /// Closes every connection, cancelling the calls in flight, and removes the socket file.
    public func stop() async {
        await core.stop()
    }

    /// Closes every agent connection, ending their calls and withdrawing their approvals and
    /// requests for the person, and keeps listening: the agents can connect again.
    public func disconnectAll() async {
        await core.disconnectAll()
    }

    public func statusUpdates() -> AsyncStream<AgentServerStatus> {
        observer.statuses.stream()
    }

    public func activity() -> AsyncStream<AgentActivity> {
        observer.activities.stream()
    }

    public func retireDeviceRefs(_ id: DeviceID) {
        core.retireDeviceRefs(deviceId: id.rawValue)
    }

    /// Reserves refs for the visible review anchors. The agents can use them once the
    /// person saves this screen with elements.
    public func snapshotUIRefs(deviceID: DeviceID, tree: UIElement) -> [ReviewElementAnchor] {
        let nodes = FfiUiNode.flatten(tree)
        let json = core.snapshotUiRefs(deviceId: deviceID.rawValue, nodes: nodes)
        return (try? JSONDecoder().decode([ReviewElementAnchor].self, from: Data(json.utf8))) ?? []
    }
}

extension TetherAgentServer: DeviceLifecycleObserver {
    public func devicesChanged(_ devices: [DeviceDescriptor], closing: DeviceID?) {}

    public func virtualDeviceRetired(_ id: DeviceID) {
        core.retireDevice(deviceId: id.rawValue)
    }
}

/// Why `TetherAgentServer.start()` failed.
public struct TetherAgentServerError: LocalizedError, Hashable, Sendable {
    public enum Kind: Hashable, Sendable {
        /// Unix socket paths are limited to 103 bytes.
        case socketPathTooLong
        /// Another server answers on the socket.
        case alreadyRunning
        /// Something that is not a socket is in the way.
        case notASocket
        case system
    }

    public var kind: Kind
    public var path: String?
    /// A sentence for the person.
    public var message: String

    public var errorDescription: String? { message }

    init(_ error: FfiServerError) {
        switch error {
        case .PathTooLong(let path, _, let message): (kind, self.path, self.message) = (.socketPathTooLong, path, message)
        case .AlreadyRunning(let path, let message): (kind, self.path, self.message) = (.alreadyRunning, path, message)
        case .NotASocket(let path, let message): (kind, self.path, self.message) = (.notASocket, path, message)
        case .System(let message): (kind, self.path, self.message) = (.system, nil, message)
        }
    }
}

extension TetherAgentServer {
    /// Stops a browser's capture only if it still runs. The proxy service makes the
    /// comparison and stops the capture under the same device lock.
    public func stopCapture(on deviceID: String, captureID: UInt64) async throws {
        guard let network else { throw DeviceError.unsupported("network capture") }
        try await network.stopCapture(deviceID: DeviceID(deviceID), captureID: captureID)
    }

    /// Cleanup for a browser's failed automatic route reset. The proxy service checks
    /// under its device lock that no later capture is running.
    public func retryPendingRouteReset(on deviceID: String) async throws {
        guard let network else { throw DeviceError.unsupported("network capture") }
        try await network.retryPendingRouteReset(deviceID: DeviceID(deviceID))
    }

    /// The host uses this only to finish the movie a browser session left running.
    public func stopRecording(on deviceID: String, writing movie: URL) async throws {
        guard let recording else { throw DeviceError.unsupported("screen recording") }
        try await DeviceHoldsAdapter.stopRecording(writing: movie, on: DeviceID(deviceID), recording)
    }

    /// The movie the recording running on the device `deviceID` writes, or nil when it is not
    /// being recorded. How the host tells the recording a browser's device session started from
    /// one started since, by someone else.
    public func runningRecording(on deviceID: String) async -> URL? {
        await recording?.activeRecordings().first { $0.deviceID.rawValue == deviceID }?.url
    }
}
