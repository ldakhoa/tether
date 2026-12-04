import Foundation
import Observation
import TetherCore
import TetherPrompts

/// Settings ▸ Agents ▸ Alert Me When a Device Needs Me. While it is on and an agent works on a
/// device, watches that device's screen (`PromptWatcher`) for a prompt only the person can
/// answer (Face ID, Touch ID, passcode, Apple Account, purchase), and shows it as a request in
/// the handoff centre without blocking the agent. The request goes when the prompt does.
///
/// An agent works on a device from its first tool call naming the device until `idleTimeout`
/// after its last call finished (a call still running keeps it working). Nothing is read from a
/// device no agent is using. The watcher reads the device's tree every 1–4 s (see
/// `PromptWatcher`) and only on iPhones and iPads that can read it.
@MainActor
@Observable
final class DevicePromptMonitor {
    /// How long after an agent's last call on a device its screen is still watched.
    static let idleTimeout: Duration = .seconds(30)

    /// Prompt events for one device: a `PromptWatcher` on its session in the app, a script in tests.
    typealias Source = @MainActor (DeviceID) -> AsyncStream<PromptEvent>

    private(set) var isEnabled: Bool
    /// The devices being watched now.
    private(set) var watchedDevices: Set<DeviceID> = []

    @ObservationIgnored private let center: HandoffCenter
    @ObservationIgnored private let store: UserDefaults?
    @ObservationIgnored private let source: Source
    @ObservationIgnored private let idleTimeout: Duration
    /// Called when the person turns the setting on (to ask for notification permission).
    @ObservationIgnored var onEnable: (() -> Void)?
    /// Settings ▸ Automation: when it allows, a passcode prompt is answered with the saved
    /// passcode before it reaches the person.
    @ObservationIgnored var automation: DeviceAutomation?
    @ObservationIgnored private var watches: [DeviceID: Watch] = [:]
    /// Devices whose tree cannot be read (Android, an iPhone without the UI test runner), until
    /// they go away; not tried again on every call.
    @ObservationIgnored private var unreadable: Set<DeviceID> = []

    private final class Watch {
        var events: Task<Void, Never>?
        var idle: Task<Void, Never>?
        /// Calls on the device that have started and not finished.
        var running: Set<UUID> = []
        /// The agent of the last call, named in the request.
        var client: AgentClient?
        /// Requests raised, by prompt identity.
        var raised: [String: UUID] = [:]
        /// Passcode prompts Automation is answering, by prompt identity.
        var automating: Set<String> = []
    }

    /// - Parameters:
    ///   - store: where the setting is kept; nil keeps it in memory (the demo and tests).
    ///   - enabled: the setting when the store holds no choice.
    init(
        center: HandoffCenter,
        store: UserDefaults?,
        enabled: Bool = true,
        idleTimeout: Duration = DevicePromptMonitor.idleTimeout,
        source: @escaping Source
    ) {
        self.center = center
        self.store = store
        self.source = source
        self.idleTimeout = idleTimeout
        isEnabled = store?.object(forKey: Preferences.alertWhenDeviceNeedsPerson) as? Bool ?? enabled
    }

    isolated deinit {
        for watch in watches.values {
            watch.events?.cancel()
            watch.idle?.cancel()
        }
    }

    func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        store?.set(enabled, forKey: Preferences.alertWhenDeviceNeedsPerson)
        if enabled {
            onEnable?()
        } else {
            for id in Array(watches.keys) { stop(id) }
        }
    }

    /// An agent's call started or finished. Starts watching its device, or keeps watching it.
    func agentActivity(_ activity: AgentActivity) {
        guard isEnabled, let id = activity.deviceID, !unreadable.contains(id) else { return }
        let watch = watches[id] ?? start(id)
        watch.client = activity.client
        if activity.outcome == .running {
            watch.running.insert(activity.id)
        } else {
            watch.running.remove(activity.id)
        }
        armIdleTimer(id, watch)
    }

    /// The booted devices changed: a device that went away is no longer watched.
    func devicesChanged(booted: Set<DeviceID>) {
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

    private func stop(_ id: DeviceID) {
        guard let watch = watches.removeValue(forKey: id) else { return }
        watchedDevices.remove(id)
        watch.events?.cancel()
        watch.idle?.cancel()
        for request in watch.raised.values { center.withdraw(request) }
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
        if watch.raised.values.contains(where: { center.item($0) != nil }) {
            armIdleTimer(id, watch)
        } else {
            stop(id)
        }
    }

    private func handle(_ event: PromptEvent, on id: DeviceID) {
        guard let watch = watches[id] else { return }
        switch event {
        case .appeared(let prompt):
            guard prompt.needsPerson, watch.raised[prompt.identity] == nil, !watch.automating.contains(prompt.identity) else { return }
            // The agent already asked the person to take over this device.
            guard !center.items(for: id).contains(where: { $0.origin == .agent }) else { return }
            let request = HandoffRequest(
                client: watch.client, deviceID: id, reason: .authentication, message: Self.message(for: prompt)
            )
            let title = Self.title(for: prompt)
            if prompt.kind == .passcode, let automation, automation.mode.allowsAutomation {
                watch.automating.insert(prompt.identity)
                Task { [weak self, weak watch] in
                    let handled = await automation.handles(request)
                    // Raised only when Tether could not answer it and the prompt is still there.
                    guard let self, let watch, watch.automating.remove(prompt.identity) != nil, !handled,
                          self.watches[id] === watch
                    else { return }
                    watch.raised[prompt.identity] = self.center.raise(request, title: title)
                }
                return
            }
            watch.raised[prompt.identity] = center.raise(request, title: title)
        case .disappeared(let prompt):
            watch.automating.remove(prompt.identity)
            if let request = watch.raised.removeValue(forKey: prompt.identity) {
                center.withdraw(request)
            }
        }
    }

    // MARK: Words

    static func title(for prompt: Prompt) -> String {
        switch prompt.kind {
        case .biometric:
            let text = [prompt.title, prompt.message].compactMap { $0 }.joined(separator: " ")
            return text.localizedCaseInsensitiveContains("Touch ID") ? "Touch ID needed" : "Face ID needed"
        case .passcode: return "Passcode needed"
        case .appleAccount: return "Apple Account password needed"
        case .purchase: return "Purchase needs you"
        default: return HandoffTitle.yourTurn
        }
    }

    static func message(for prompt: Prompt) -> String {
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
        let what = said.map { "The device shows “\($0)”." } ?? fallback
        return "\(what) Answer it on the device, then choose I’m Done."
    }

    // MARK: Live source

    /// A `PromptWatcher` on the device's session, on iPhones and iPads that can read their tree.
    static func liveSource(registry: DeviceRegistry) -> Source {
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
