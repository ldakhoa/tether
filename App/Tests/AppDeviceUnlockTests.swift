import Synchronization
import Testing
import TetherCore
@testable import Tether

/// The two places the app keeps a device's passcode, seen as one by agents and browsers.
struct AppDeviceUnlockTests {
    private final class Keypad: DeviceUnlockProvider {
        let saved = Mutex(DeviceUnlockStatus.Saved.none)
        let used = Mutex(0)
        let forgotten = Mutex(0)
        let asksForPasscode = Mutex(false)

        func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus {
            let asks = asksForPasscode.withLock { $0 }
            return DeviceUnlockStatus(canUnlock: true, isLocked: !asks, saved: saved.withLock { $0 }, asksForPasscode: asks)
        }
        func useSavedPasscode(
            on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceUnlockOutcome {
            used.withLock { $0 += 1 }
            return .unlocked
        }
        func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome { .unlocked }
        func forgetPasscode(of id: DeviceID) async throws {
            forgotten.withLock { $0 += 1 }
            saved.withLock { $0 = .none }
        }
        func openKeypad(on id: DeviceID, by typist: String) async throws {}
        func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws {}
    }

    private final class Phone: DeviceUnlocker {
        let locked = Mutex(true)
        let typed = Mutex<[Passcode]>([])
        func isLocked() async throws -> Bool? { locked.withLock { $0 } }
        func showPasscodeEntry() async throws {}
        func isShowingPasscodeEntry() async throws -> Bool { typed.withLock { $0.isEmpty } }
        func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
            onFirstKey()
            typed.withLock { $0.append(passcode) }
            locked.withLock { $0 = false }
        }
    }

    private let phone = DeviceID("00000000-0000-0000-0000-00000000A001")

    private func make(mode: AutomationMode = .ask) -> (AppDeviceUnlock, Keypad, Phone, InMemoryPasscodeStore) {
        let keypad = Keypad(), device = Phone(), store = InMemoryPasscodeStore()
        let automation = DeviceAutomation(mode: mode, store: store, person: HandoffCenterStub(), unlockers: { _ in device })
        return (AppDeviceUnlock(keypad: keypad, automation: automation), keypad, device, store)
    }

    private struct HandoffCenterStub: HandoffProvider {
        func requestUser(_ request: HandoffRequest) async -> HandoffOutcome { .declined }
    }

    @Test func automationsPasscodeIsUsedWhenTheKeypadHasNone() async throws {
        let (unlock, keypad, device, store) = make()
        #expect(await unlock.unlockStatus(of: phone, fresh: true).saved == .none)
        let code = try #require(Passcode("012345"))
        store.save(code, for: phone, deviceName: "Test iPhone")
        let status = await unlock.unlockStatus(of: phone, fresh: true)
        #expect(status.saved == .withoutTouchID && status.canUnlock && !status.isAllowedForAgents)
        guard case .failed = await unlock.useSavedPasscode(on: phone, for: "Agent", allowingWithoutTouchID: { false }) else {
            Issue.record("Automation’s passcode needs no fingerprint, and nobody allowed that.")
            return
        }
        #expect(device.typed.withLock { $0.isEmpty })
        #expect(await unlock.useSavedPasscode(on: phone, for: "Agent", allowingWithoutTouchID: { true }) == .unlocked)
        #expect(device.typed.withLock { $0 } == [code])
        #expect(keypad.used.withLock { $0 } == 0)
    }

    @Test func automationsPasscodeAnswersAPromptOfAnUnlockedDevice() async throws {
        let (unlock, keypad, device, store) = make()
        keypad.asksForPasscode.withLock { $0 = true }
        device.locked.withLock { $0 = false }
        let code = try #require(Passcode("012345"))
        store.save(code, for: phone, deviceName: "Test iPhone")
        #expect(await unlock.unlockStatus(of: phone, fresh: true).asksForPasscode)
        #expect(await unlock.useSavedPasscode(on: phone, for: "Agent", allowingWithoutTouchID: { true }) == .unlocked)
        #expect(device.typed.withLock { $0 } == [code])
    }

    @Test func theKeypadsPasscodeComesFirstAndForgettingRemovesBoth() async throws {
        let (unlock, keypad, device, store) = make(mode: .always)
        store.save(try #require(Passcode("012345")), for: phone, deviceName: "Test iPhone")
        keypad.saved.withLock { $0 = .touchID }
        let status = await unlock.unlockStatus(of: phone, fresh: true)
        #expect(status.saved == .touchID && status.isAllowedForAgents)
        #expect(await unlock.useSavedPasscode(on: phone, for: nil, allowingWithoutTouchID: { false }) == .unlocked)
        #expect(keypad.used.withLock { $0 } == 1)
        #expect(device.typed.withLock { $0.isEmpty })
        try await unlock.forgetPasscode(of: phone)
        #expect(await unlock.unlockStatus(of: phone, fresh: true).saved == .none)
        #expect(store.saved().isEmpty)
        #expect(keypad.forgotten.withLock { $0 } == 1)
    }
}
