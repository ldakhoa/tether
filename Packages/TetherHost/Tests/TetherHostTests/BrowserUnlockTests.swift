import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
@testable import TetherHost
@testable import TetherRemoteHost

/// The Unlock keypad of a paired page: what it may do, and what it never learns.
@Suite(.timeLimit(.minutes(1)))
struct BrowserUnlockTests {
    private final class Lock: DeviceUnlockProvider {
        struct State {
            var status = DeviceUnlockStatus(canUnlock: true, isLocked: true, isTouchIDAvailable: true)
            var outcome = DeviceUnlockOutcome.unlocked
            var calls: [String] = []
            var fresh: [Bool] = []
            var error: DeviceUnlockError?
        }
        let state = Mutex(State())
        var calls: [String] { state.withLock { $0.calls } }

        private func note(_ call: String) throws {
            try state.withLock {
                $0.calls.append(call)
                if let error = $0.error { throw error }
            }
        }
        func unlockStatus(of id: DeviceID, fresh: Bool) async -> DeviceUnlockStatus {
            state.withLock {
                $0.fresh.append(fresh)
                return $0.status
            }
        }
        func useSavedPasscode(
            on id: DeviceID, for client: String?, allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceUnlockOutcome {
            try? note("saved for \(client ?? "nobody")\(allowingWithoutTouchID() ? ", also without Touch ID" : "")")
            return state.withLock { $0.outcome }
        }
        func enterPasscode(_ passcode: Passcode, on id: DeviceID, remembering memory: PasscodeMemory) async -> DeviceUnlockOutcome {
            try? note("enter \(memory.rawValue)")
            return state.withLock { $0.outcome }
        }
        func forgetPasscode(of id: DeviceID) async throws { try note("forget") }
        func openKeypad(on id: DeviceID, by typist: String) async throws { try note("open") }
        func pressKeys(_ keys: [LockScreenKey], on id: DeviceID, by typist: String) async throws { try note("press \(keys.count)") }
    }

    private struct Nobody: HandoffProvider {
        func requestUser(_ request: HandoffRequest) async -> HandoffOutcome { .declined }
    }

    private static func registry(_ change: (inout DeviceDescriptor) -> Void = { _ in }) async -> (DeviceRegistry, DeviceDescriptor) {
        var phone = FakeBackend.sampleDevices(backendID: "fake")[0]
        phone.kind = .physical
        phone.platform = .iOS
        phone.state = .booted
        change(&phone)
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        return (registry, phone)
    }

    private static func call(_ arguments: String, on device: DeviceDescriptor, by browser: String = "browser-1") -> RemoteToolCall {
        RemoteToolCall(clientID: browser, clientName: "Test Browser", deviceID: device.id.rawValue,
                       tool: "passcode_keypad", argumentsJSON: arguments)
    }

    private static func object(_ output: RemoteToolOutput) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: Data(output.text.utf8)) as? [String: Any])
    }

    @Test func eachActionReachesTheDeviceAndAnswersInTheSameShape() async throws {
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock, access: SavedPasscodeAccess(allowsAll: { true }))

        let status = try await unlock.pressKeypad(Self.call(#"{"action":"status"}"#, on: phone))
        #expect(status.text == #"{"locked":true,"result":"ready","saved":"none","saved_allowed":true,"touch_id_available":true}"#)
        #expect(lock.state.withLock { $0.fresh } == [true])

        #expect(try Self.object(await unlock.pressKeypad(Self.call(#"{"action":"open"}"#, on: phone)))["result"] as? String == "ready")
        let pressed = try await unlock.pressKeypad(Self.call(#"{"action":"press","keys":["1","0","delete","return"]}"#, on: phone))
        #expect(try Self.object(pressed)["result"] as? String == "sent")
        // Only `status` asks the device: a key must not wait for its answer.
        #expect(lock.state.withLock { $0.fresh } == [true, false, false])

        let entered = try Self.object(await unlock.pressKeypad(
            Self.call(#"{"action":"enter","code":"0123","remember":"without_touch_id"}"#, on: phone)
        ))
        // The device just said so, whatever its last reading was.
        #expect(entered["result"] as? String == "unlocked" && entered["locked"] as? Bool == false)
        _ = try await unlock.pressKeypad(Self.call(#"{"action":"enter","code":"Lake side-7!"}"#, on: phone))
        _ = try await unlock.pressKeypad(Self.call(#"{"action":"forget"}"#, on: phone))
        lock.state.withLock { $0.status.saved = .touchID }
        _ = try await unlock.pressKeypad(Self.call(#"{"action":"saved"}"#, on: phone))
        #expect(lock.calls == ["open", "press 4", "enter without_touch_id", "enter no", "forget", "saved for Test Browser, also without Touch ID"])

        lock.state.withLock { $0.status.isLocked = nil }
        let unknown = try await unlock.pressKeypad(Self.call(#"{"action":"status"}"#, on: phone))
        #expect(unknown.text.contains(#""locked":null"#))
    }

    @Test func outcomesOtherThanUnlockedAreToldApart() async throws {
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock)
        let enter = Self.call(#"{"action":"enter","code":"0123","remember":"touch_id"}"#, on: phone)
        lock.state.withLock { $0.outcome = .stillLocked }
        #expect(try Self.object(await unlock.pressKeypad(enter))["result"] as? String == "still_locked")
        lock.state.withLock { $0.outcome = .unlockedNotSaved }
        let notSaved = try Self.object(await unlock.pressKeypad(enter))
        #expect(notSaved["result"] as? String == "unlocked_not_saved" && notSaved["message"] is String)
        lock.state.withLock { $0.outcome = .cancelled }
        await #expect(throws: RemoteToolRefusal("Touch ID was cancelled at the Mac.")) { try await unlock.pressKeypad(enter) }
        lock.state.withLock { $0.outcome = .failed("The device went away.") }
        await #expect(throws: RemoteToolRefusal("The device went away.")) { try await unlock.pressKeypad(enter) }
        lock.state.withLock { $0.error = DeviceUnlockError("The device is busy.") }
        await #expect(throws: RemoteToolRefusal("The device is busy.")) {
            try await unlock.pressKeypad(Self.call(#"{"action":"open"}"#, on: phone))
        }
        // The page's keypad goes on after this one.
        lock.state.withLock { $0.error = DeviceUnlockError("Someone else is typing.", isBusy: true) }
        await #expect(throws: RemoteToolRefusal("Someone else is typing.", code: .busy)) {
            try await unlock.pressKeypad(Self.call(#"{"action":"press","keys":["1"]}"#, on: phone))
        }
    }

    @Test func aPasscodeSavedWithoutTouchIDNeedsTheOwnersConsentEachTime() async throws {
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        let allowed = Mutex(false)
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock,
                                   access: SavedPasscodeAccess(allowsAll: { allowed.withLock { $0 } }))
        let saved = Self.call(#"{"action":"saved"}"#, on: phone)
        lock.state.withLock { $0.status.saved = .withoutTouchID }
        await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(saved) }
        #expect(lock.calls.isEmpty)
        allowed.withLock { $0 = true }
        _ = try await unlock.pressKeypad(saved)
        allowed.withLock { $0 = false }
        await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(saved) }
        #expect(lock.calls.count == 1)
        // One behind Touch ID asks for a finger at the Mac instead.
        lock.state.withLock { $0.status.saved = .touchID }
        _ = try await unlock.pressKeypad(saved)
        // It may not turn into one without Touch ID after that look.
        #expect(lock.calls == ["saved for Test Browser, also without Touch ID", "saved for Test Browser"])
    }

    /// Remember passcode, then use it: the browser that had the passcode, and no other.
    @Test func theBrowserInWhichThePasscodeWasRememberedMayUseIt() async throws {
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        let access = SavedPasscodeAccess()
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock, access: access)
        let status = #"{"action":"status"}"#, saved = #"{"action":"saved"}"#
        let remember = #"{"action":"enter","code":"0123","remember":"without_touch_id"}"#
        lock.state.withLock { $0.status.saved = .withoutTouchID }
        #expect(try Self.object(await unlock.pressKeypad(Self.call(status, on: phone)))["saved_allowed"] as? Bool == false)

        // One that did not work, one not saved, one not to be remembered and one behind Touch ID.
        for (outcome, enter) in [
            (DeviceUnlockOutcome.stillLocked, remember), (.unlockedNotSaved, remember), (.unlocked, #"{"action":"enter","code":"0123"}"#),
            (.unlocked, #"{"action":"enter","code":"0123","remember":"touch_id"}"#),
        ] {
            lock.state.withLock { $0.outcome = outcome }
            _ = try await unlock.pressKeypad(Self.call(enter, on: phone))
            #expect(!access.allows("browser-1", on: phone.id))
        }

        let entered = try await unlock.pressKeypad(Self.call(remember, on: phone))
        #expect(try Self.object(entered)["saved_allowed"] as? Bool == true)
        #expect(try Self.object(await unlock.pressKeypad(Self.call(saved, on: phone)))["result"] as? String == "unlocked")
        #expect(lock.calls.last == "saved for Test Browser, also without Touch ID")
        await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(Self.call(saved, on: phone, by: "browser-2")) }

        access.revoke(device: phone.id)
        await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(Self.call(saved, on: phone)) }
    }

    @Test(arguments: [
        "", "[]", "{}", #"{"action":"peek"}"#, #"{"action":"status","code":"0123"}"#, #"{"action":"press"}"#,
        #"{"action":"press","keys":[]}"#, #"{"action":"press","keys":["12"]}"#, #"{"action":"press","keys":["٣"]}"#,
        #"{"action":"press","keys":["a"]}"#, #"{"action":"press","keys":[1]}"#, #"{"action":"press","keys":["1"],"device":"other"}"#,
        #"{"action":"enter"}"#, #"{"action":"enter","code":""}"#, #"{"action":"enter","code":"pässword"}"#, #"{"action":"enter","code":"01\n23"}"#,
        #"{"action":"enter","code":123456}"#, #"{"action":"enter","code":"0123","remember":"no"}"#,
        #"{"action":"enter","code":"0123","remember":true}"#, #"{"action":"enter","code":"0123","reason":"x"}"#,
    ])
    func whatIsNotExactlyAKeypadRequestIsRefusedWithoutRepeatingIt(arguments: String) async throws {
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock, access: SavedPasscodeAccess(allowsAll: { true }))
        await #expect(throws: RemoteToolRefusal("The keypad request is not valid.")) {
            try await unlock.pressKeypad(Self.call(arguments, on: phone))
        }
        #expect(lock.calls.isEmpty)
    }

    @Test func moreKeysThanAKeypadTakesAtOnceAreRefused() async throws {
        #expect(BrowserUnlock.Action(json: #"{"action":"press","keys":["1"\#(String(repeating: #","1""#, count: 31))]}"#) != nil)
        #expect(BrowserUnlock.Action(json: #"{"action":"press","keys":["1"\#(String(repeating: #","1""#, count: 32))]}"#) == nil)
    }

    @Test func onlyAConnectedRealPhoneHasAKeypad() async throws {
        for change: (inout DeviceDescriptor) -> Void in [
            { $0.kind = .simulator }, { $0.state = .shutdown }, { $0.platform = .watchOS },
        ] {
            let (registry, device) = await Self.registry(change)
            let lock = Lock()
            let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock)
            await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(Self.call(#"{"action":"open"}"#, on: device)) }
            #expect(lock.calls.isEmpty)
        }
        let (registry, phone) = await Self.registry()
        let lock = Lock()
        lock.state.withLock { $0.status.canUnlock = false }
        let unlock = BrowserUnlock(registry: registry, person: nil, unlock: lock)
        await #expect(throws: RemoteToolRefusal.self) { try await unlock.pressKeypad(Self.call(#"{"action":"status"}"#, on: phone)) }
    }

    @Test func theKeypadIsOfferedWithNobodyAtTheMacAndTheRequestIsNot() async throws {
        let (registry, _) = await Self.registry()
        let both = BrowserUnlock(registry: registry, person: Nobody(), unlock: Lock())
        #expect(both.tools(attended: true).map(\.name) == ["request_unlock", "passcode_keypad"])
        #expect(both.tools(attended: false).map(\.name) == ["passcode_keypad"])
        // The page is told that the person is asked only for the request.
        #expect(both.askingTools == ["request_unlock"])
        let requestOnly = BrowserUnlock(registry: registry, person: Nobody())
        #expect(requestOnly.tools(attended: true).map(\.name) == ["request_unlock"])
        #expect(requestOnly.tools(attended: false).isEmpty)
        #expect(BrowserUnlock(registry: registry, person: nil, unlock: Lock()).askingTools.isEmpty)
        // Touch ID waits for a finger, as long as a question does.
        #expect(RemoteToolLimits.limit(for: "passcode_keypad", asks: false) == RemoteToolLimits.askingTimeout)
    }
}
