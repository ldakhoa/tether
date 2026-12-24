import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherDaemonCore

/// The unlock commands typed at the terminal of `tether serve`.
struct TerminalUnlockTests {
    private final class Lock: DeviceUnlockProvider {
        struct State {
            var status = DeviceUnlockStatus(canUnlock: true, isLocked: true, isTouchIDAvailable: true)
            var outcome = DeviceUnlockOutcome.unlocked
            var calls: [String] = []
        }
        let state: Mutex<State>
        init(_ change: (inout State) -> Void = { _ in }) {
            var state = State()
            change(&state)
            self.state = Mutex(state)
        }
        var calls: [String] { state.withLock { $0.calls } }
        func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus { state.withLock { $0.status } }
        func useSavedPasscode(
            on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceUnlockOutcome {
            state.withLock {
                $0.calls.append("saved")
                return $0.outcome
            }
        }
        func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome {
            state.withLock {
                $0.calls.append("enter \(memory.rawValue)")
                return $0.outcome
            }
        }
        func forgetPasscode(of id: DeviceID) async throws { state.withLock { $0.calls.append("forget") } }
        func openKeypad(on id: DeviceID, by typist: String) async throws {}
        func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws {}
    }

    private func unlock(_ lock: Lock, code: String? = "0123") -> TerminalUnlock {
        TerminalUnlock(provider: lock, output: DaemonOutput(json: true), readCode: { code.flatMap(Passcode.init) })
    }

    @Test func eachCommandDoesWhatItSays() async throws {
        let lock = Lock()
        #expect(try await unlock(lock).run(.enter, on: "phone"))
        #expect(try await unlock(lock).run(.remember, on: "phone"))
        #expect(try await unlock(lock).run(.rememberWithoutTouchID, on: "phone"))
        lock.state.withLock { $0.status.saved = .touchID }
        #expect(try await unlock(lock).run(.touchid, on: "phone"))
        lock.state.withLock { $0.status.saved = .withoutTouchID }
        #expect(try await unlock(lock).run(.unlock, on: "phone"))
        // Forgetting unlocks nothing: the request still waits.
        #expect(try await !unlock(lock).run(.forget, on: "phone"))
        #expect(lock.calls == ["enter no", "enter touch_id", "enter without_touch_id", "saved", "saved", "forget"])
    }

    @Test func aCommandThatDoesNotFitWhatIsSavedSendsNothing() async throws {
        let none = Lock()
        #expect(try await !unlock(none).run(.touchid, on: "phone"))
        #expect(try await !unlock(none).run(.unlock, on: "phone"))
        let behindTouchID = Lock { $0.status.saved = .touchID }
        #expect(try await !unlock(behindTouchID).run(.unlock, on: "phone"))
        #expect(try await !unlock(behindTouchID).run(.remember, on: "phone"))
        // A host that keeps no passcodes still types one.
        let forgetful = Lock { $0.status.saved = .unavailable }
        #expect(try await !unlock(forgetful).run(.remember, on: "phone"))
        #expect(try await unlock(forgetful).run(.enter, on: "phone"))
        let noTouchID = Lock { $0.status.isTouchIDAvailable = false }
        #expect(try await !unlock(noTouchID).run(.remember, on: "phone"))
        #expect(try await !unlock(noTouchID, code: nil).run(.enter, on: "phone"))
        #expect(none.calls.isEmpty && behindTouchID.calls.isEmpty && noTouchID.calls.isEmpty)
        #expect(forgetful.calls == ["enter no"])
    }

    @Test func onlyAnUnlockedDeviceAnswersTheRequest() async throws {
        for (outcome, answers) in [
            (DeviceUnlockOutcome.unlocked, true), (.unlockedNotSaved, true), (.stillLocked, false), (.cancelled, false), (.failed("No."), false),
        ] {
            #expect(try await unlock(Lock { $0.outcome = outcome }).run(.enter, on: "phone") == answers, "\(outcome)")
        }
        await #expect(throws: CancellationError.self) {
            _ = try await unlock(Lock { $0.status.canUnlock = false }).run(.enter, on: "phone")
        }
    }
}
