import Foundation
import Observation
import TetherCore
import TetherPhysical
import TetherPrompts

/// While it is on and an agent works on a device, watches that device's screen (`PromptWatcher`)
/// for a prompt only the person can answer (Face ID, Touch ID, passcode, Apple Account, purchase),
/// and puts it on the host's list of requests without blocking the agent. The request goes when the
/// prompt does.
///
/// An agent works on a device from its first tool call naming the device until `idleTimeout`
/// after its last call finished (a call still running keeps it working). Nothing is read from a
/// device no agent is using, except while Tether's own test runner starts on it: iOS may ask for the
/// passcode first, and the runner fails when nobody enters it. That prompt is put on the list
/// whether or not the monitor is on, and no other is. The watcher reads the device's tree every
/// 1–4 s (see `PromptWatcher`) and only on iPhones and iPads that can read it.
///
/// A locked device's own passcode page is no request: whoever wants the device open has the
/// mirror's Unlock button.
@MainActor
@Observable
public final class PersonPromptMonitor {
    /// How long after an agent's last call on a device its screen is still watched.
    public static let idleTimeout: Duration = .seconds(30)

    /// Prompt events for one device: a `PromptWatcher` on its session in the app, a script in tests.
    public typealias Source = @MainActor (DeviceID) -> AsyncStream<PromptEvent>
    /// Whether the device is locked; nil when it does not say.
    public typealias LockState = @Sendable (DeviceID) async -> Bool?

    public private(set) var isEnabled: Bool
    /// The devices being watched now.
    public private(set) var watchedDevices: Set<DeviceID> = []

    @ObservationIgnored private let requests: any PersonRequestList
    @ObservationIgnored private let source: Source
    @ObservationIgnored private let isLocked: LockState?
    @ObservationIgnored private let idleTimeout: Duration
    /// Called when the person turns it on or off, before `onEnable`.
    @ObservationIgnored public var onChange: ((Bool) -> Void)?
    /// Called when the person turns it on (to ask for notification permission).
    @ObservationIgnored public var onEnable: (() -> Void)?
    /// When its mode allows, a passcode prompt is answered with the saved passcode before it
    /// reaches the person.
    @ObservationIgnored public var automation: DeviceAutomation?
    @ObservationIgnored private var watches: [DeviceID: Watch] = [:]
    /// Devices unavailable to the prompt watcher. Retry after they disconnect and return.
    @ObservationIgnored private var unreadable: Set<DeviceID> = []
    /// The devices on which Tether's test runner is starting.
    @ObservationIgnored private var startingRunners: Set<DeviceID> = []

    private final class Watch {
        var events: Task<Void, Never>?
        var idle: Task<Void, Never>?
        /// Calls on the device that have started and not finished.
        var running: Set<UUID> = []
        /// The agent of the last call, named in the request. Nil while no agent works on the device:
        /// only the test runner's prompt counts then.
        var client: AgentClient?
        /// The prompt on screen.
        var shown: Prompt?
        /// Requests raised, by prompt identity.
        var raised: [String: UUID] = [:]
        /// Passcode prompts Automation is answering, or whose device is asked whether it is locked, by
        /// prompt identity.
        var pending: Set<String> = []
    }

    public init(
        requests: any PersonRequestList, enabled: Bool = true, idleTimeout: Duration = PersonPromptMonitor.idleTimeout,
        isLocked: LockState? = nil, source: @escaping Source
    ) {
        self.isLocked = isLocked
        self.requests = requests
        self.source = source
        self.idleTimeout = idleTimeout
        isEnabled = enabled
    }

    isolated deinit {
        for watch in watches.values {
            watch.events?.cancel()
            watch.idle?.cancel()
        }
    }

    public func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        onChange?(enabled)
        if enabled {
            onEnable?()
        } else {
            for id in Array(watches.keys) { agentLeft(id) }
        }
    }

    /// An agent's call started or finished. Starts watching its device, or keeps watching it.
    public func agentActivity(_ activity: AgentActivity) {
        guard isEnabled, let id = activity.deviceID, !unreadable.contains(id) else { return }
        let watch = watches[id] ?? start(id)
        let isFirst = watch.client == nil
        watch.client = activity.client
        if activity.outcome == .running {
            watch.running.insert(activity.id)
        } else {
            watch.running.remove(activity.id)
        }
        armIdleTimer(id, watch)
        // One that did not count before there was an agent.
        if isFirst, let shown = watch.shown { raise(shown, on: id, for: watch) }
    }

    /// The devices on which Tether's test runner is starting now (`PhysicalDeviceBackend`).
    public func runnersStarting(on devices: Set<DeviceID>) {
        let ended = startingRunners.subtracting(devices)
        startingRunners = devices
        for id in devices where watches[id] == nil && !unreadable.contains(id) { _ = start(id) }
        for id in ended where watches[id].map({ $0.client == nil }) == true { stop(id) }
    }

    /// The booted devices changed: a device that went away is no longer watched.
    public func devicesChanged(booted: Set<DeviceID>) {
        for id in watches.keys where !booted.contains(id) { stop(id) }
        unreadable.formIntersection(booted)
    }

    private func start(_ id: DeviceID) -> Watch {
        let watch = Watch()
        watches[id] = watch
        watchedDevices.insert(id)
        let events = source(id)
        watch.events = Task { [weak self] in
            for await event in events {
                self?.handle(event, on: id)
            }
            // The device cannot read its tree: nothing more to watch.
            guard !Task.isCancelled, let self else { return }
            self.unreadable.insert(id)
            self.stop(id)
        }
        return watch
    }

    /// Ends a watch kept for an agent, unless the test runner is starting on the device.
    private func agentLeft(_ id: DeviceID) {
        guard startingRunners.contains(id), let watch = watches[id] else { return stop(id) }
        watch.idle?.cancel()
        watch.running = []
        watch.client = nil
        guard watch.shown?.isForTestRunner != true else { return }
        for request in watch.raised.values { requests.withdraw(request) }
        watch.raised = [:]
        watch.pending = []
    }

    private func stop(_ id: DeviceID) {
        guard let watch = watches.removeValue(forKey: id) else { return }
        watchedDevices.remove(id)
        watch.events?.cancel()
        watch.idle?.cancel()
        for request in watch.raised.values { requests.withdraw(request) }
    }

    private func armIdleTimer(_ id: DeviceID, _ watch: Watch) {
        watch.idle?.cancel()
        watch.idle = nil
        // A call still running (a long one, or `request_user` itself) keeps the agent working.
        guard watch.running.isEmpty else { return }
        let timeout = idleTimeout
        watch.idle = Task { [weak self, weak watch] in
            try? await Task.sleep(for: timeout)
            guard !Task.isCancelled, let self, let watch else { return }
            self.idleTimerFired(id, watch)
        }
    }

    private func idleTimerFired(_ id: DeviceID, _ watch: Watch) {
        guard watches[id] === watch else { return }
        // An agent stuck at a prompt goes quiet: keep watching until the prompt goes or the person
        // answers it, checking again after another idle period.
        if !Set(requests.openRequests.map(\.request.id)).isDisjoint(with: watch.raised.values) {
            armIdleTimer(id, watch)
        } else {
            agentLeft(id)
        }
    }

    private func handle(_ event: PromptEvent, on id: DeviceID) {
        guard let watch = watches[id] else { return }
        switch event {
        case .appeared(let prompt):
            watch.shown = prompt
            raise(prompt, on: id, for: watch)
        case .disappeared(let prompt):
            watch.shown = nil
            watch.pending.remove(prompt.identity)
            if let request = watch.raised.removeValue(forKey: prompt.identity) {
                requests.withdraw(request)
            }
        }
    }

    private func raise(_ prompt: Prompt, on id: DeviceID, for watch: Watch) {
        guard prompt.needsPerson, watch.client != nil || prompt.isForTestRunner,
              watch.raised[prompt.identity] == nil, !watch.pending.contains(prompt.identity)
        else { return }
        // The agent already asked the person to take over this device.
        guard !requests.openRequests.contains(where: { $0.isWaiting && $0.request.deviceID == id }) else { return }
        let isOurs = prompt.isForTestRunner && startingRunners.contains(id)
        let request = HandoffRequest(
            client: watch.client, deviceID: id, reason: .authentication, message: isOurs ? Self.runnerMessage : Self.message(for: prompt)
        )
        let title = PersonRequestTitle.of(prompt)
        let automation = automation.flatMap { $0.mode.allowsAutomation ? $0 : nil }
        // The test runner's prompt comes up on an unlocked device.
        let isLocked = prompt.isForTestRunner ? nil : isLocked
        if prompt.kind == .passcode, automation != nil || isLocked != nil {
            watch.pending.insert(prompt.identity)
            Task { [weak self, weak watch] in
                var isSettled = await automation?.handles(request) == true
                if !isSettled { isSettled = await isLocked?(id) == true }
                // Raised only when Tether could not answer it and the prompt is still there.
                guard let self, let watch, watch.pending.remove(prompt.identity) != nil, !isSettled,
                      self.watches[id] === watch
                else { return }
                watch.raised[prompt.identity] = self.requests.raise(request, title: title)
            }
            return
        }
        watch.raised[prompt.identity] = requests.raise(request, title: title)
    }

    // MARK: Words

    /// Short enough for a card over the device.
    static let runnerMessage = "Tether’s test runner needs the passcode to start. "
        + "To stop iOS asking, turn on Enable UI Automation in the device’s Settings ▸ Developer."

    public static func message(for prompt: Prompt) -> String {
        let shown = [prompt.title, prompt.message].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        let said = shown.isEmpty ? nil : shown.joined(separator: " ")
        let fallback = switch prompt.kind {
        case .biometric: "The device is waiting for Face ID or Touch ID."
        case .passcode: "The device is asking for its passcode."
        case .appleAccount: "The device is asking for an Apple Account password."
        case .purchase: "The device is asking to confirm a purchase."
        default: "The device is showing a prompt only you can answer."
        }
        // Its own quotation marks become single ones inside these.
        return said.map {
            "The device shows “\($0.replacingOccurrences(of: "“", with: "‘").replacingOccurrences(of: "”", with: "’"))”."
        } ?? fallback
    }

    // MARK: Live source

    /// What a real iPhone or iPad says of its lock.
    public static func liveLock(registry: DeviceRegistry) -> LockState {
        { id in await (try? await registry.session(for: id) as? PhysicalDeviceSession)?.readScreenState()?.isLocked }
    }

    /// A `PromptWatcher` on the device's session, on iPhones and iPads that can read their tree.
    public static func liveSource(registry: DeviceRegistry) -> Source {
        { id in
            AsyncStream { continuation in
                let task = Task.detached(priority: .utility) {
                    guard let session = try? await registry.session(for: id),
                          [.iOS, .iPadOS].contains(session.device.platform),
                          session.capabilities.contains(.uiTree)
                    else {
                        continuation.finish()
                        return
                    }
                    for await event in PromptWatcher(session: session).events() {
                        continuation.yield(event)
                    }
                    continuation.finish()
                }
                continuation.onTermination = { _ in task.cancel() }
            }
        }
    }
}
