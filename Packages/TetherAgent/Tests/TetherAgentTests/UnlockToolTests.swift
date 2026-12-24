import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// `unlock_device` through the server's own socket: what reaches the Mac's passcodes, and what an
/// agent is told.
@Suite("Unlock tool")
struct UnlockToolTests {
    private final class Lock: DeviceUnlockProvider {
        struct State {
            var status = DeviceUnlockStatus(canUnlock: true, isLocked: true, saved: .withoutTouchID)
            var outcome = DeviceUnlockOutcome.unlocked
            var calls: [String] = []
            var forgetting: DeviceUnlockError?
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
                $0.calls.append("saved \(id.rawValue) for \(client ?? "nobody")")
                return $0.outcome
            }
        }
        func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome {
            state.withLock {
                $0.calls.append("enter")
                return $0.outcome
            }
        }
        func forgetPasscode(of id: DeviceID) async throws {
            try state.withLock {
                $0.calls.append("forget")
                if let error = $0.forgetting { throw error }
            }
        }
        func openKeypad(on id: DeviceID, by typist: String) async throws {}
        func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws {}
    }

    private let phone = "TEST-PHONE"

    private func fixture(_ lock: Lock, approvals: [ScriptedApprovals.Answer] = [.decide(.deny)]) -> Fixture {
        let phone = DeviceDescriptor(
            id: DeviceID(phone), name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone 18 Pro", modelIdentifier: nil, state: .booted, backendID: "fake"
        )
        return Fixture(approvals: approvals, options: { $0.unlock = lock }, registryBackends: { _ in [FakeBackend(devices: [phone])] })
    }

    @Test func aSavedPasscodeIsUsedOnlyAfterTheApproval() async throws {
        let lock = Lock()
        let fixture = fixture(lock, approvals: [.decide(.deny), .decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        #expect(try await client.call("unlock_device", ["device": .string(phone)]).isError)
        #expect(lock.calls.isEmpty)
        let unlocked = try await client.call("unlock_device", ["device": .string(phone)])
        #expect(!unlocked.isError, "\(unlocked.text)")
        #expect(lock.calls == ["saved TEST-PHONE for swift-tests"])
        #expect(fixture.approvals.requests.count == 2)
        #expect(fixture.approvals.requests.allSatisfy { $0.askedEveryTime && !$0.canStopAsking })
        #expect(fixture.handoff.requests.isEmpty)
    }

    @Test func touchIDAndAutomationNeedNoFurtherApproval() async throws {
        let lock = Lock { $0.status.saved = .touchID }
        let fixture = fixture(lock)
        let client = try await fixture.started()
        defer { client.close() }
        #expect(try await !client.call("unlock_device", ["device": .string(phone)]).isError)
        lock.state.withLock {
            $0.status.saved = .withoutTouchID
            $0.status.isAllowedForAgents = true
        }
        #expect(try await !client.call("unlock_device", ["device": .string(phone)]).isError)
        #expect(lock.calls.count == 2)
        #expect(fixture.approvals.requests.isEmpty)

        // Each way it can fail is a failed call.
        for outcome in [DeviceUnlockOutcome.stillLocked, .cancelled, .failed("The device went away.")] {
            lock.state.withLock { $0.outcome = outcome }
            #expect(try await client.call("unlock_device", ["device": .string(phone)]).isError, "\(outcome)")
        }
    }

    @Test func aPromptForThePasscodeIsAnsweredThoughTheDeviceIsNotLocked() async throws {
        let lock = Lock {
            $0.status = DeviceUnlockStatus(canUnlock: true, isLocked: false, saved: .touchID, asksForPasscode: true)
        }
        let fixture = fixture(lock)
        let client = try await fixture.started()
        defer { client.close() }
        #expect(try await client.call("unlock_device", ["device": .string(phone)]).text.contains("took its passcode"))
        #expect(lock.calls.count == 1)
        lock.state.withLock { $0.status.asksForPasscode = false }
        #expect(try await client.call("unlock_device", ["device": .string(phone)]).text.contains("is not locked"))
        #expect(lock.calls.count == 1)
    }

    @Test func withNothingSavedThePersonIsAsked() async throws {
        let lock = Lock { $0.status.saved = .none }
        let fixture = fixture(lock)
        let client = try await fixture.started()
        defer { client.close() }
        _ = try await client.call("unlock_device", ["device": .string(phone)])
        #expect(fixture.handoff.requests.first?.reason == .deviceLocked)
        #expect(fixture.handoff.requests.first?.deviceID?.rawValue == phone)
        #expect(lock.calls.isEmpty)
        // An agent has no terminal to type a passcode in, and may not pass one.
        #expect(try await client.call("unlock_device", ["device": .string(phone), "action": "enter"]).isError)
        let refusal = await #expect(throws: MCPError.self) {
            try await client.call("unlock_device", ["device": .string(phone), "passcode": "482913"])
        }
        #expect(refusal?.message.contains("482913") == false)
        #expect(lock.calls.isEmpty)
    }

    @Test func statusSaysWhatIsSavedAndForgettingAsksFirst() async throws {
        let lock = Lock { $0.status.saved = .touchID }
        let fixture = fixture(lock, approvals: [.decide(.deny), .decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let status = try await client.call("unlock_device", ["device": .string(phone), "action": "status"])
        #expect(!status.isError && status.text.contains("Touch ID"), "\(status.text)")
        #expect(fixture.approvals.requests.isEmpty)
        #expect(try await client.call("unlock_device", ["device": .string(phone), "action": "forget"]).isError)
        #expect(lock.calls.isEmpty)
        #expect(try await !client.call("unlock_device", ["device": .string(phone), "action": "forget"]).isError)
        #expect(lock.calls == ["forget"])
        lock.state.withLock { $0.forgetting = DeviceUnlockError("The Keychain didn’t answer the request.") }
        let failed = try await client.call("unlock_device", ["device": .string(phone), "action": "forget"])
        #expect(failed.isError && failed.text.contains("Keychain"))
    }
}
