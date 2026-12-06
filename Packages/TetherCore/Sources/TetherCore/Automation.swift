import Foundation
import Synchronization

// Automation: Tether unlocks a device, or types its passcode into the device's own passcode
// prompt, for an agent, with a passcode the person saved. The person picks whether it may
// (`AutomationMode`); no tool changes that. Face ID, Touch ID, purchases and Apple Account
// passwords always stay with the person.

// MARK: Passcode

/// A device passcode the person saved. Its text never shows: it prints, interpolates, dumps and
/// reflects as a placeholder, and is read only through `withText`, at the moment it is typed.
public struct Passcode: Sendable, Hashable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    private let text: String

    /// Nil for an empty passcode or one with a line break (Return would submit it early).
    public init?(_ text: String) {
        guard !text.isEmpty, !text.contains(where: \.isNewline) else { return nil }
        self.text = text
    }

    /// Digits only: typed on a keypad.
    public var isNumeric: Bool { text.allSatisfy { $0.isASCII && $0.isNumber } }

    /// The passcode's text, for the code that types it.
    public func withText<Result>(_ body: (String) throws -> Result) rethrows -> Result {
        try body(text)
    }

    /// The passcode's text, for the code that types it.
    public func withText<Result>(_ body: (String) async throws -> Result) async rethrows -> Result {
        try await body(text)
    }

    public var description: String { "<passcode>" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .struct) }
}

// MARK: Store

/// A device that has a saved passcode, as Settings lists it. Never the passcode itself.
public struct SavedPasscode: Hashable, Sendable, Identifiable {
    public var deviceID: DeviceID
    /// The device's name when the passcode was saved, for a device that is not connected now.
    public var deviceName: String

    public var id: DeviceID { deviceID }

    public init(deviceID: DeviceID, deviceName: String) {
        self.deviceID = deviceID
        self.deviceName = deviceName
    }
}

/// Where saved passcodes live: the Keychain in a build signed with a team's certificate, such as
/// the release (`KeychainPasscodeStore`); memory, until the app quits, in a build signed ad hoc
/// (see `CodeSigningKind`), in the demo and in tests.
public protocol PasscodeStore: Sendable {
    /// The devices that have a passcode, by name.
    func saved() throws -> [SavedPasscode]
    func passcode(for deviceID: DeviceID) throws -> Passcode?
    /// Saves or replaces the device's passcode.
    func save(_ passcode: Passcode, for deviceID: DeviceID, deviceName: String) throws
    /// Forgets the device's passcode. Does nothing when there is none.
    func remove(_ deviceID: DeviceID) throws
}

/// A store in memory, for tests, the demo and a build signed ad hoc.
public final class InMemoryPasscodeStore: PasscodeStore {
    private let entries = Mutex<[DeviceID: (passcode: Passcode, name: String)]>([:])

    public init() {}

    public func saved() -> [SavedPasscode] {
        entries.withLock { entries in
            entries.map { SavedPasscode(deviceID: $0.key, deviceName: $0.value.name) }
                .sorted { $0.deviceName.localizedStandardCompare($1.deviceName) == .orderedAscending }
        }
    }

    public func passcode(for deviceID: DeviceID) -> Passcode? {
        entries.withLock { $0[deviceID]?.passcode }
    }

    public func save(_ passcode: Passcode, for deviceID: DeviceID, deviceName: String) {
        entries.withLock { $0[deviceID] = (passcode, deviceName) }
    }

    public func remove(_ deviceID: DeviceID) {
        _ = entries.withLock { $0.removeValue(forKey: deviceID) }
    }
}

// MARK: Unlocking a device

/// Wakes one device, reads its lock state and types into its lock screen or system passcode
/// prompt. Android emulators do it through adb (`AndroidUnlocker`); real iPhones and iPads
/// through the input driver (`KeypadUnlocker`). Simulators have no passcode and no unlocker.
public protocol DeviceUnlocker: Sendable {
    /// Whether the device is locked now; nil when that cannot be read.
    func isLocked() async throws -> Bool?
    /// Wakes the screen and brings up the lock screen's passcode entry.
    func showPasscodeEntry() async throws
    /// Whether the screen shows the lock screen's passcode entry or the system's own passcode
    /// prompt now, and nothing else: an app's text field never counts.
    func isShowingPasscodeEntry() async throws -> Bool
    /// Types the passcode into the entry on screen and confirms it. Called only right after
    /// `isShowingPasscodeEntry` said yes. Errors must not contain the passcode.
    func type(_ passcode: Passcode) async throws
}

/// How one try with a saved passcode went.
public enum PasscodeEntryResult: Sendable, Equatable {
    /// The device was not locked; nothing was typed.
    case notLocked
    /// The passcode was typed and the device unlocked, or the prompt went away.
    case accepted
    /// The passcode was typed and the device is still locked, or the prompt still shows.
    case rejected
    /// The passcode entry did not show; nothing was typed.
    case noEntry
    /// Something failed. The text names what, never the passcode.
    case failed(String)
}

/// One try at unlocking a device or answering its passcode prompt with a saved passcode. It types
/// only after checking that the passcode entry is on screen, and only once.
public struct PasscodeEntry: Sendable {
    public var unlocker: any DeviceUnlocker
    /// How long the entry may take to show, and the device to unlock after typing.
    public var settleTimeout: Duration
    public var checkInterval: Duration
    var sleep: @Sendable (Duration) async throws -> Void

    public init(unlocker: any DeviceUnlocker, settleTimeout: Duration = .seconds(5), checkInterval: Duration = .milliseconds(300)) {
        self.init(unlocker: unlocker, settleTimeout: settleTimeout, checkInterval: checkInterval) { try await Task.sleep(for: $0) }
    }

    /// With a custom sleep, for tests.
    public init(
        unlocker: any DeviceUnlocker, settleTimeout: Duration, checkInterval: Duration,
        sleep: @escaping @Sendable (Duration) async throws -> Void
    ) {
        self.unlocker = unlocker
        self.settleTimeout = settleTimeout
        self.checkInterval = checkInterval
        self.sleep = sleep
    }

    /// Wakes the device, brings up the lock screen's passcode entry, types the passcode and checks
    /// that the device unlocked.
    public func unlock(with passcode: Passcode) async -> PasscodeEntryResult {
        do {
            guard let locked = try await unlocker.isLocked() else {
                return .failed("Tether can’t tell whether the device is locked.")
            }
            guard locked else { return .notLocked }
            try await unlocker.showPasscodeEntry()
            guard try await waitUntil({ try await unlocker.isShowingPasscodeEntry() }) else { return .noEntry }
            if let failure = await type(passcode) { return failure }
            return try await waitUntil({ try await unlocker.isLocked() == false }) ? .accepted : .rejected
        } catch is CancellationError {
            return .failed("Cancelled.")
        } catch {
            return .failed(Self.describe(error))
        }
    }

    /// Types the passcode into the passcode prompt on screen and checks that it went away.
    public func answerPrompt(with passcode: Passcode) async -> PasscodeEntryResult {
        do {
            guard try await unlocker.isShowingPasscodeEntry() else { return .noEntry }
            if let failure = await type(passcode) { return failure }
            return try await waitUntil({ try await unlocker.isShowingPasscodeEntry() == false }) ? .accepted : .rejected
        } catch is CancellationError {
            return .failed("Cancelled.")
        } catch {
            return .failed(Self.describe(error))
        }
    }

    /// Types, hiding whatever the error said: it could echo what was typed.
    private func type(_ passcode: Passcode) async -> PasscodeEntryResult? {
        do {
            try await unlocker.type(passcode)
            return nil
        } catch {
            return .failed("Typing the passcode failed.")
        }
    }

    /// Checks `condition` now and then until it holds or `settleTimeout` passes.
    private func waitUntil(_ condition: () async throws -> Bool) async throws -> Bool {
        let deadline = ContinuousClock.now + settleTimeout
        while true {
            if try await condition() { return true }
            if ContinuousClock.now >= deadline { return false }
            try await sleep(checkInterval)
        }
    }

    /// An error from reading the lock state or waking the device (no passcode was typed yet).
    private static func describe(_ error: any Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? "The device didn’t respond."
    }
}

// MARK: Mode

/// Whether Tether may unlock devices and type saved passcodes for agents (Settings ▸ Automation).
public enum AutomationMode: String, Sendable, CaseIterable, Identifiable {
    /// Every unlock and passcode prompt goes to the person, as a handoff.
    case ask
    /// Allowed until Tether quits; never saved.
    case untilQuit
    /// Allowed, also after Tether starts again.
    case always

    public var id: String { rawValue }
    public var allowsAutomation: Bool { self != .ask }
}

// MARK: Automation

/// Unlocks devices and types saved passcodes for agents when the mode allows it, and hands
/// everything else to the person.
///
/// - As the agent server's `ScreenGate`, it runs before an agent's input or app launch reaches
///   a device: a locked device is unlocked, or the person is asked to unlock it.
/// - As a `HandoffProvider` in front of the app's own, it takes the unlock and passcode requests
///   it can (from `request_user`, or its own as the gate) and passes the rest on.
///
/// A passcode that does not work is forgotten after its one try, and the person is asked. The
/// passcode never leaves this type's callers: nothing it returns or throws contains it.
public final class DeviceAutomation: HandoffProvider, ScreenGate {
    /// The unlocker for a device, or nil for devices Tether cannot unlock (simulators, a phone
    /// without the input driver).
    public typealias UnlockerSource = @Sendable (DeviceID) async -> (any DeviceUnlocker)?

    /// What Automation can do for a request.
    public enum Action: Sendable, Equatable {
        /// Unlock the device from its lock screen.
        case unlock
        /// Type the passcode into the system's passcode prompt on screen.
        case passcodePrompt
    }

    /// How doing an action went.
    public enum Outcome: Sendable, Equatable {
        case done
        /// No passcode is saved for the device.
        case noPasscode
        /// Tether cannot unlock this device.
        case unsupported
        /// The passcode did not work; it was forgotten.
        case rejected
        /// Something failed; the passcode, if any, is kept.
        case failed(String)
    }

    private struct State {
        var mode: AutomationMode
        /// When each device was last seen unlocked by the gate, so a burst of taps reads its
        /// lock state once.
        var seenUnlocked: [DeviceID: ContinuousClock.Instant] = [:]
        var onPasscodesChanged: (@Sendable () -> Void)?
    }

    /// How long a device seen unlocked is not checked again.
    public static let unlockedCheckInterval: Duration = .seconds(3)

    public let store: any PasscodeStore
    private let unlockers: UnlockerSource
    private let person: any HandoffProvider
    private let entry: @Sendable (any DeviceUnlocker) -> PasscodeEntry
    private let state: Mutex<State>

    /// - Parameters:
    ///   - mode: the mode to start in (the app passes the saved one).
    ///   - person: asks the person (the app's handoff centre).
    ///   - entry: how a try is made, for tests that want a short timeout.
    public init(
        mode: AutomationMode = .ask,
        store: any PasscodeStore,
        person: any HandoffProvider,
        unlockers: @escaping UnlockerSource,
        entry: @escaping @Sendable (any DeviceUnlocker) -> PasscodeEntry = { PasscodeEntry(unlocker: $0) }
    ) {
        self.store = store
        self.person = person
        self.unlockers = unlockers
        self.entry = entry
        state = Mutex(State(mode: mode))
    }

    public var mode: AutomationMode { state.withLock { $0.mode } }

    /// Only the person changes the mode (Settings and the handoff banner); no tool calls this.
    public func setMode(_ mode: AutomationMode) {
        state.withLock { $0.mode = mode }
    }

    /// Called after a passcode is forgotten because it did not work.
    public func setOnPasscodesChanged(_ handler: (@Sendable () -> Void)?) {
        state.withLock { $0.onPasscodesChanged = handler }
    }

    /// What Automation could do for a request, whatever the mode: unlocking a locked device, or
    /// a passcode prompt. Face ID, Touch ID, purchases and Apple Account passwords are nil.
    public static func action(for request: HandoffRequest) -> Action? {
        guard request.deviceID != nil else { return nil }
        switch request.reason {
        case .deviceLocked: return .unlock
        case .authentication:
            let message = request.message
            // The same reading as the request's title ("Passcode needed").
            guard message.localizedCaseInsensitiveContains("passcode"),
                  !message.localizedCaseInsensitiveContains("Face ID"),
                  !message.localizedCaseInsensitiveContains("Touch ID"),
                  !message.localizedCaseInsensitiveContains("Apple Account"),
                  !message.localizedCaseInsensitiveContains("Apple ID"),
                  !message.localizedCaseInsensitiveContains("purchase")
            else { return nil }
            return .passcodePrompt
        case .agentRequest: return nil
        }
    }

    /// Whether Tether can unlock the device at all.
    public func canUnlock(_ deviceID: DeviceID) async -> Bool {
        await unlockers(deviceID) != nil
    }

    /// Does the action with the saved passcode, whatever the mode: the person asked for it (the
    /// banner's choice, Save & Enter). A passcode that does not work is forgotten.
    public func perform(_ action: Action, on deviceID: DeviceID) async -> Outcome {
        guard let unlocker = await unlockers(deviceID) else { return .unsupported }
        let passcode: Passcode?
        do {
            passcode = try store.passcode(for: deviceID)
        } catch {
            return .failed("Tether couldn’t read the saved passcode.")
        }
        guard let passcode else { return .noPasscode }
        let attempt = entry(unlocker)
        let result = switch action {
        case .unlock: await attempt.unlock(with: passcode)
        case .passcodePrompt: await attempt.answerPrompt(with: passcode)
        }
        switch result {
        case .accepted, .notLocked:
            markUnlocked(deviceID)
            return .done
        case .rejected:
            // Never tried twice.
            try? store.remove(deviceID)
            state.withLock { $0.onPasscodesChanged }?()
            return .rejected
        case .noEntry:
            return .failed("The passcode entry didn’t show, so nothing was typed.")
        case .failed(let reason):
            return .failed(reason)
        }
    }

    /// Does what the request asks when the mode allows it and a passcode is saved. True when it
    /// did, and the request need not reach the person.
    public func handles(_ request: HandoffRequest) async -> Bool {
        guard mode.allowsAutomation, let deviceID = request.deviceID, let action = Self.action(for: request) else { return false }
        return await perform(action, on: deviceID) == .done
    }

    // MARK: HandoffProvider

    /// Takes the request when it can, else asks the person.
    public func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        if await handles(request) { return .done }
        if Task.isCancelled { return .cancelled }
        return await person.requestUser(request)
    }

    // MARK: ScreenGate

    public func prepare(_ session: any DeviceSession) async throws {
        let device = session.device
        guard device.kind != .simulator else { return }
        if let seen = state.withLock({ $0.seenUnlocked[device.id] }), ContinuousClock.now - seen < Self.unlockedCheckInterval {
            return
        }
        guard let unlocker = await unlockers(device.id) else { return }
        // Unknown counts as unlocked: the tool goes on as it did before Automation.
        guard (try? await unlocker.isLocked()) == true else {
            markUnlocked(device.id)
            return
        }
        let request = HandoffRequest(
            deviceID: device.id, reason: .deviceLocked,
            message: "\(device.name) is locked. Unlock it so the agent can go on, then choose I’m Done."
        )
        switch await requestUser(request) {
        case .done:
            markUnlocked(device.id)
        case .declined:
            throw DeviceError.operationFailed(
                "\(device.name) is locked, and the person chose not to unlock it. Ask them with request_user if the task needs the device."
            )
        case .cancelled:
            throw CancellationError()
        }
    }

    private func markUnlocked(_ deviceID: DeviceID) {
        state.withLock { $0.seenUnlocked[deviceID] = .now }
    }
}

/// Runs before an agent's input, app launch or link reaches a device's screen, so a locked device
/// can be unlocked first (`DeviceAutomation`).
public protocol ScreenGate: Sendable {
    /// Returns when the screen can take the agent's input; throws to stop the tool.
    func prepare(_ session: any DeviceSession) async throws
}
