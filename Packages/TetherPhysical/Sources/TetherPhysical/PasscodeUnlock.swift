import Foundation
import Synchronization
import TetherCore

/// Unlocks real iPhones and iPads with the passcodes kept by `MirrorPasscode`, for the browser page,
/// agents, the `tether` command and the terminal of `tether serve`.
///
/// It handles one request for a device at a time, so that two people typing cannot mix their digits,
/// and sends every passcode once. A saved passcode that did not visibly unlock the device is not used
/// again until it is saved anew, forgotten or seen to work.
///
/// On a device that is not locked but asks for its passcode, the same requests answer that prompt.
public actor PasscodeUnlock: DeviceUnlockProvider {
    /// Keeps the lock state of a device whose keypad is open up to date, so that a key need not
    /// wait for a reading first.
    private struct Watch {
        let session: PhysicalDeviceSession
        let updates: AsyncStream<DeviceScreenState>
        var end: Task<Void, Never>?
    }

    private let registry: DeviceRegistry
    /// Nil in a build whose signature changes with every build: it keeps no passcodes.
    private let store: MirrorPasscode?
    private let isTouchIDAvailable: @Sendable () -> Bool
    /// How long after its last key a keypad's lock state is still followed.
    private let watchTime: Duration
    private var prompts: PasscodePrompts?
    private var busy: Set<DeviceID> = []
    private var watches: [DeviceID: Watch] = [:]

    public init(registry: DeviceRegistry, store: MirrorPasscode?) {
        self.init(registry: registry, store: store, isTouchIDAvailable: { MirrorPasscode.isTouchIDAvailable }, watchTime: .seconds(120))
    }

    init(registry: DeviceRegistry, store: MirrorPasscode?, isTouchIDAvailable: @escaping @Sendable () -> Bool, watchTime: Duration) {
        self.registry = registry
        self.store = store
        self.isTouchIDAvailable = isTouchIDAvailable
        self.watchTime = watchTime
    }

    /// Has the prompts of devices that are not locked answered this way. Without it they are left alone.
    public func setPrompts(_ prompts: PasscodePrompts) { self.prompts = prompts }

    // MARK: DeviceUnlockProvider

    public func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus {
        guard let session = try? await session(for: id) else { return DeviceUnlockStatus(canUnlock: false) }
        let state = fresh ? await session.readScreenState() : session.lastScreenState
        let saved: DeviceUnlockStatus.Saved = switch await store?.status(id) {
        case .missing: .none
        case .saved: .touchID
        case .savedWithoutTouchID: .withoutTouchID
        case .unavailable, nil: .unavailable
        }
        return DeviceUnlockStatus(
            canUnlock: true, isLocked: state?.isLocked, saved: saved, isTouchIDAvailable: store != nil && isTouchIDAvailable(),
            asksForPasscode: state?.isLocked == false ? await prompts?.isShown(id) == true : false
        )
    }

    public func useSavedPasscode(
        on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceUnlockOutcome {
        await attempt(on: id) { [self] field in
            guard let store, [.saved, .savedWithoutTouchID].contains(await store.status(id)) else {
                return .failed("No passcode is saved for this device.")
            }
            // Before anyone is asked for a fingerprint, and again when it is about to be sent.
            guard await !store.isDoubtful(id) else { return .failed(Self.doubtful) }
            let code: Passcode
            do {
                code = try await store.load(id, name: field.session.device.name, client: client, allowingWithoutTouchID: allowingWithoutTouchID())
            } catch MirrorPasscode.Failure.cancelled {
                return .cancelled
            } catch is CancellationError {
                return .cancelled
            } catch {
                return .failed((error as? MirrorPasscode.Failure)?.errorDescription ?? "The saved passcode could not be read.")
            }
            guard await store.beginTry(id, isPersonAsking: false) else { return .failed(Self.doubtful) }
            let sent = await send(code, to: field)
            await store.endTry(id, sent.isProven ? .unlocked : sent.isOut ? .unconfirmed : .notSent)
            return sent.outcome
        }
    }

    public func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome {
        guard passcode.isTypeableOnLockScreen else {
            return .failed("Tether can type only the letters, digits and symbols of a US keyboard, up to \(Passcode.longestOnLockScreen). Nothing was sent.")
        }
        if memory != .no {
            guard store != nil else { return .failed("This Tether can’t save passcodes. Nothing was sent.") }
            guard memory != .touchID || isTouchIDAvailable() else { return .failed("Touch ID isn’t available on this Mac right now. Nothing was sent.") }
        }
        return await attempt(on: id, alreadyUnlocked: .failed("The device isn’t locked, so nothing was sent.")) { [self] field in
            let sent = await send(passcode, to: field)
            guard sent.outcome == .unlocked, memory != .no, let store else { return sent.outcome }
            guard sent.isProven else { return .unlockedNotSaved }
            let name = field.session.device.name
            do {
                // Also when the caller has gone meanwhile.
                try await Task { try await store.save(passcode, for: id, name: name, requiringTouchID: memory == .touchID) }.value
                return .unlocked
            } catch {
                return .unlockedNotSaved
            }
        }
    }

    public func forgetPasscode(of id: DeviceID) async throws {
        guard let store else { throw DeviceUnlockError("This Tether can’t save passcodes, so there is none to forget.") }
        do { try await store.forget(id) } catch { throw DeviceUnlockError("The Keychain didn’t answer the request.") }
    }

    public func openKeypad(on id: DeviceID, by typist: String) async throws {
        try await exclusively(on: id) { [self] in
            let session = try await session(for: id)
            // An unlocked device has no keypad; its status says so.
            guard try await wake(session) else { return }
            try await type([.showKeypad, .clear], on: session, by: typist)
        }
    }

    public func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws {
        try await exclusively(on: id) { [self] in
            let session = try await session(for: id)
            // Without a keypad opened a moment ago nothing follows the lock state yet.
            if watches[id]?.session !== session { _ = await watched(session).readScreenState() }
            try await type(keys.map { key in
                switch key {
                case .digit(let digit): .digit(digit)
                case .delete: .delete
                case .submit: .submit
                }
            }, on: session, by: typist)
        }
    }

    // MARK: One try

    private static let unavailable = "Tether can’t type on this device’s lock screen. Set up control of the device, or unlock the device itself."
    private static let doubtful = "Tether did not see the saved passcode unlock this device last time, so it was not sent again. "
        + "Enter the device’s passcode, or forget the saved one."
    private static let unsent = "Tether couldn’t reach the device’s lock screen, so nothing was sent. Try again, or unlock the device itself."
    private static let untold = "Tether couldn’t tell whether the passcode arrived. Check the device itself."

    /// Where a passcode is wanted.
    private struct Field {
        let session: PhysicalDeviceSession
        /// Whether the session is still the device's.
        let isCurrent: @Sendable () -> Bool
        /// Set when the device is not locked and asks for the passcode itself.
        let prompts: PasscodePrompts?
    }

    private struct Sent {
        var outcome: DeviceUnlockOutcome
        /// Some of the passcode went out.
        var isOut: Bool
        /// The device showed that the passcode is right.
        var isProven = false
    }

    private func session(for id: DeviceID) async throws -> PhysicalDeviceSession {
        guard let device = await registry.devices().first(where: { $0.id == id }), device.kind == .physical, device.isBooted,
              device.platform == .iOS || device.platform == .iPadOS,
              let session = try? await registry.session(for: id) as? PhysicalDeviceSession, session.supportsLockScreenKeypad
        else { throw DeviceUnlockError(Self.unavailable) }
        return session
    }

    /// Runs `body` unless another request for the device runs.
    private func exclusively<Value: Sendable>(on id: DeviceID, _ body: () async throws -> Value) async throws -> Value {
        guard busy.insert(id).inserted else {
            throw DeviceUnlockError("Another request to unlock this device is running. Wait for it to finish.", isBusy: true)
        }
        defer {
            busy.remove(id)
            // The wait may have run out while the request, for example its Touch ID prompt, went on.
            if let watch = watches[id] { watched(watch.session) }
        }
        return try await body()
    }

    private func attempt(
        on id: DeviceID, alreadyUnlocked: DeviceUnlockOutcome = .unlocked,
        _ body: (Field) async -> DeviceUnlockOutcome
    ) async -> DeviceUnlockOutcome {
        do {
            return try await exclusively(on: id) {
                let session = try await self.session(for: id)
                guard let isCurrent = await registry.registrationCheck(for: session) else { throw DeviceUnlockError(Self.unavailable) }
                if try await wake(session) { return await body(Field(session: session, isCurrent: isCurrent, prompts: nil)) }
                guard let prompts, await prompts.isShown(id) else { return alreadyUnlocked }
                return await body(Field(session: session, isCurrent: isCurrent, prompts: prompts))
            }
        } catch let error as DeviceUnlockError {
            return .failed(error.message)
        } catch {
            return .cancelled
        }
    }

    /// Follows the lock state of the session's device from now until `watchTime` after its last use.
    @discardableResult private func watched(_ session: PhysicalDeviceSession) -> PhysicalDeviceSession {
        let id = session.device.id
        let updates = if let watch = watches[id], watch.session === session { watch.updates } else { session.screenStateUpdates() }
        watches[id]?.end?.cancel()
        watches[id] = Watch(session: session, updates: updates, end: Task { [weak self, watchTime] in
            guard (try? await Task.sleep(for: watchTime)) != nil else { return }
            await self?.endWatch(id)
        })
        return session
    }

    private func endWatch(_ id: DeviceID) {
        // A request on its way still needs it, and begins a new wait when it ends.
        guard !Task.isCancelled, !busy.contains(id) else { return }
        watches[id] = nil
    }

    /// Lights a dark screen, and says whether the device is locked. Throws when it does not say.
    @discardableResult private func wake(_ session: PhysicalDeviceSession) async throws -> Bool {
        var state = await watched(session).readScreenState()
        if case .asleep = state {
            do { try await session.pressButton(.home) } catch { throw DeviceUnlockError("Wake the device, then try again.") }
            let deadline = ContinuousClock.now + .seconds(5)
            repeat {
                try await Task.sleep(for: .milliseconds(300))
                state = await session.readScreenState()
                if state == .locked || state == .available { break }
            } while ContinuousClock.now < deadline
        }
        switch state {
        case .locked: return true
        case .available: return false
        case .asleep: throw DeviceUnlockError("Wake the device, then try again.")
        case nil: throw DeviceUnlockError("Tether can’t tell whether the device is locked. Unlock the device itself.")
        }
    }

    /// Types on the lock screen. What went wrong is told without the error's own words, which
    /// belong to a request that carried digits.
    private func type(
        _ inputs: [PhysicalDeviceSession.LockScreenInput], on session: PhysicalDeviceSession, by typist: String
    ) async throws {
        do {
            try await session.sendLockScreenInput(inputs, by: typist)
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as DeviceUnlockError {
            throw error
        } catch {
            throw DeviceUnlockError("Couldn’t send the key. Unlock the device itself.")
        }
    }

    /// Sends the passcode once.
    private func send(_ code: Passcode, to field: Field) async -> Sent {
        guard !Task.isCancelled else { return Sent(outcome: .cancelled, isOut: false) }
        guard field.isCurrent() else { return Sent(outcome: .failed(Self.unavailable), isOut: false) }
        let session = field.session
        if let prompts = field.prompts { return await answer(prompts, on: session.device.id, with: code) }
        let isOut = Mutex(false)
        do {
            try await session.enterPasscode(code, showingKeypad: true) { isOut.withLock { $0 = true } }
        } catch is CancellationError where !isOut.withLock({ $0 }) {
            return Sent(outcome: .cancelled, isOut: false)
        } catch {
            return isOut.withLock { $0 } ? Sent(outcome: .failed(Self.untold), isOut: true) : Sent(outcome: .failed(Self.unsent), isOut: false)
        }
        // The answer is wanted also when the caller has gone: it says whether the passcode is right.
        guard let isUnlocked = try? await Task(operation: { try await session.confirmsUnlock() }).value else {
            return Sent(outcome: .failed(Self.untold), isOut: true)
        }
        guard isUnlocked else { return Sent(outcome: .stillLocked, isOut: true) }
        // A device that was replaced meanwhile has not confirmed anything.
        guard field.isCurrent() else { return Sent(outcome: .failed(Self.untold), isOut: true) }
        return Sent(outcome: .unlocked, isOut: true, isProven: true)
    }

    private func answer(_ prompts: PasscodePrompts, on id: DeviceID, with code: Passcode) async -> Sent {
        switch await prompts.answer(code, id) {
        case .accepted: Sent(outcome: .unlocked, isOut: true, isProven: true)
        // The prompt went, perhaps because somebody cancelled it.
        case .dismissed: Sent(outcome: .unlocked, isOut: true)
        case .rejected: Sent(outcome: .failed("The device did not take that passcode, and still asks for it."), isOut: true)
        case .unconfirmed: Sent(outcome: .failed(Self.untold), isOut: true)
        case .notLocked, .noEntry: Sent(outcome: .failed("The device no longer asks for its passcode, so nothing was sent."), isOut: false)
        case .failed(let reason): Sent(outcome: .failed(reason), isOut: false)
        }
    }
}
