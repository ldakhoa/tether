import Foundation
import Synchronization
import TetherCore
import TetherPhysical

/// The passcodes the Unlock keypad saved on this Mac, as `KeypadPasscodes` uses them.
public protocol KeypadPasscodeStore: Sendable {
    func status(_ id: DeviceID) async -> MirrorPasscode.Status
    func load(_ id: DeviceID, name: String, client: String?, allowingWithoutTouchID: Bool) async throws -> Passcode
    func save(_ value: Passcode, for id: DeviceID, name: String, requiringTouchID: Bool) async throws
    func beginTry(_ id: DeviceID, isPersonAsking: Bool) async -> Bool
    func endTry(_ id: DeviceID, _ result: MirrorPasscode.TryResult) async
}

extension MirrorPasscode: KeypadPasscodeStore {}

/// Types passcodes for requests with the ones the Unlock keypad and the terminal keep. Its
/// `DeviceAutomation` acts for nobody but the person and keeps nothing itself.
public struct KeypadPasscodes: RequestPasscodes {
    /// Something noted while a passcode is on its way: `sent`, that it began to leave for the device,
    /// which tells a wrong one from one that was never tried, and `taken`, that it was right.
    private final class Note: Sendable {
        @TaskLocal static var sent: Note?
        private let value = Mutex(false)
        var isMade: Bool { value.withLock { $0 } }
        func make() { value.withLock { $0 = true } }
    }

    private struct NotingUnlocker: DeviceUnlocker {
        let base: any DeviceUnlocker

        func isLocked() async throws -> Bool? { try await base.isLocked() }
        func showPasscodeEntry() async throws { try await base.showPasscodeEntry() }
        func confirmsLocked() async throws -> Bool? { try await base.confirmsLocked() }
        func isShowingPasscodeEntry() async throws -> Bool { try await base.isShowingPasscodeEntry() }
        func isPasscodeEntryGone() async throws -> Bool? { try await base.isPasscodeEntryGone() }
        func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
            let sent = Note.sent
            try await base.type(passcode) {
                sent?.make()
                onFirstKey()
            }
        }
    }

    private struct Nobody: HandoffProvider {
        func requestUser(_ request: HandoffRequest) async -> HandoffOutcome { .declined }
    }

    private let automation: DeviceAutomation
    private let store: (any KeypadPasscodeStore)?

    /// - Parameter store: Nil when this build keeps no passcodes.
    public init(store: (any KeypadPasscodeStore)?, unlockers: @escaping DeviceAutomation.UnlockerSource) {
        self.init(store: store, unlockers: unlockers) { PasscodeEntry(unlocker: $0) }
    }

    init(
        store: (any KeypadPasscodeStore)?, unlockers: @escaping DeviceAutomation.UnlockerSource,
        entry: @escaping @Sendable (any DeviceUnlocker) -> PasscodeEntry
    ) {
        automation = DeviceAutomation(
            mode: .ask, store: InMemoryPasscodeStore(), person: Nobody(), unlockers: unlockers,
            entry: { entry(NotingUnlocker(base: $0)) }
        )
        self.store = store
    }

    public func offer(for device: DeviceDescriptor) async -> PersonRequest.PasscodeOffer {
        // An emulator's identifier may name another emulator tomorrow.
        guard device.kind == .physical else { return .init(canRemember: false, saved: .none) }
        return switch await store?.status(device.id) {
        case .missing: .init(canRemember: true, saved: .none)
        case .savedWithoutTouchID: .init(canRemember: true, saved: .withoutTouchID)
        // Not replaced by a copy that opens without a fingerprint.
        case .saved: .init(canRemember: false, saved: .touchID)
        case .unavailable, nil: .init(canRemember: false, saved: .none)
        }
    }

    public func enter(
        _ passcode: Passcode, for action: DeviceAutomation.Action, on device: DeviceDescriptor, remembering: Bool
    ) async -> DeviceAutomation.Outcome {
        guard remembering else { return await automation.perform(action, with: passcode, on: device.id) }
        return await automation.perform(action, with: passcode, on: device.id) {
            guard let store else { throw MirrorPasscode.Failure.unavailable }
            // Also when the page has gone meanwhile.
            try await Task { try await store.save(passcode, for: device.id, name: device.name, requiringTouchID: false) }.value
        }
    }

    public func useSaved(
        for action: DeviceAutomation.Action, on device: DeviceDescriptor, by client: String?,
        allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceAutomation.Outcome {
        guard let store else { return .noPasscode }
        switch await store.status(device.id) {
        case .saved: break
        case .savedWithoutTouchID where allowingWithoutTouchID(): break
        case .savedWithoutTouchID: return .failed(BrowserRequests.savedNotAllowed)
        case .missing, .unavailable: return .noPasscode
        }
        let passcode: Passcode
        do {
            passcode = try await store.load(device.id, name: device.name, client: client, allowingWithoutTouchID: allowingWithoutTouchID())
        } catch {
            return .failed((error as? MirrorPasscode.Failure)?.errorDescription ?? "The saved passcode could not be read.")
        }
        guard await store.beginTry(device.id, isPersonAsking: client == nil) else {
            return .failed("Tether did not see the saved passcode work last time, so it was not sent again. Enter the passcode instead.")
        }
        let sent = Note(), taken = Note()
        let outcome = await Note.$sent.withValue(sent) {
            await automation.perform(action, with: passcode, on: device.id) { taken.make() }
        }
        await store.endTry(device.id, !sent.isMade ? .notSent : taken.isMade ? .unlocked : .unconfirmed)
        switch outcome {
        case .done, .doneNotSaved: return .done
        case _ where sent.isMade:
            return .failed("The saved passcode didn’t work, so it won’t be used again until it is saved anew. Enter the passcode instead.")
        default: return outcome
        }
    }
}
