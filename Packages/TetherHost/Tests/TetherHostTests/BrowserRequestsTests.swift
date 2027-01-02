import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
@testable import TetherHost
import TetherRemoteHost

/// What a paired page learns of the requests for its person, and what it may do about them.
@Suite(.timeLimit(.minutes(1)))
struct BrowserRequestsTests {
    private final class List: PersonRequests {
        struct State {
            var open: [PersonRequest] = []
            var readings = 0
            var answers: [HandoffOutcome] = []
            var typed: [(count: Int, remembering: Bool)] = []
            var savedUses = 0
            /// Whether the last use could have been without Touch ID.
            var allowed = false
            var outcome = DeviceAutomation.Outcome.done
            /// Runs once, after the list was read.
            var afterReading: (@Sendable () -> Void)?
        }
        let state = Mutex(State())
        private let changed = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)

        init(_ open: [PersonRequest] = []) { state.withLock { $0.open = open } }

        func set(_ open: [PersonRequest]) {
            state.withLock { $0.open = open }
            changed.send(())
        }
        func open() async -> [PersonRequest] {
            let (open, then) = state.withLock { state in
                state.readings += 1
                defer { state.afterReading = nil }
                return (state.open, state.afterReading)
            }
            then?()
            return open
        }
        func changes() -> AsyncStream<Void> { changed.stream() }
        func answer(_ id: UUID, with outcome: HandoffOutcome) async {
            state.withLock { $0.answers.append(outcome) }
            set(state.withLock { $0.open }.filter { $0.id != id })
        }
        func enterPasscode(_ passcode: Passcode, for id: UUID, remembering: Bool) async -> DeviceAutomation.Outcome {
            state.withLock {
                $0.typed.append((passcode.withText { $0.count }, remembering))
                return $0.outcome
            }
        }
        func useSavedPasscode(
            for id: UUID, by client: String, allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceAutomation.Outcome {
            state.withLock {
                $0.savedUses += 1
                $0.allowed = allowingWithoutTouchID()
                return $0.outcome
            }
        }
    }

    private static let id = UUID(uuidString: "00000000-0000-0000-0000-00000000A001")!

    private static func passcode(
        saved: PersonRequest.PasscodeOffer.Saved = .none, canRemember: Bool = true, isWorking: Bool = false
    ) -> PersonRequest {
        PersonRequest(
            id: id, deviceID: "PHONE", deviceName: "Test iPhone", kind: .passcode, title: "Passcode needed",
            message: "The device shows “Enter Passcode”.", isWaiting: false,
            passcode: .init(canRemember: canRemember, saved: saved), isWorking: isWorking
        )
    }

    private static func call(_ arguments: String, on device: String = "", by browser: String = "browser-1") -> RemoteToolCall {
        RemoteToolCall(clientID: browser, clientName: "Test Browser", deviceID: device, tool: "device_requests", argumentsJSON: arguments)
    }

    private static func object(_ output: RemoteToolOutput) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: Data(output.text.utf8)) as? [String: Any])
    }

    private static func revision(_ output: RemoteToolOutput) throws -> String {
        try #require(try object(output)["revision"] as? String)
    }

    private static func refusal(_ requests: BrowserRequests, _ arguments: String, on device: String = "") async -> String? {
        do {
            _ = try await requests.run(call(arguments, on: device))
            return nil
        } catch {
            return (error as? RemoteToolRefusal)?.message ?? "\(error)"
        }
    }

    private static func requests(
        _ list: List, access: SavedPasscodeAccess = SavedPasscodeAccess(), longestWait: Duration = .seconds(30),
        watch: RequestWatch = RequestWatch()
    ) -> BrowserRequests {
        BrowserRequests(list, access: access, watch: watch, longestWait: longestWait)
    }

    @Test func theFirstWaitAnswersAtOnceWithEveryFieldWritten() async throws {
        let turn = PersonRequest(id: UUID(), kind: .turn, title: "Your turn", message: "Sign in", askedBy: "Test Agent", isWaiting: true)
        let output = try await Self.requests(List([Self.passcode(saved: .withoutTouchID), turn])).run(Self.call(#"{"action":"wait"}"#))
        let object = try Self.object(output)
        #expect(Set(object.keys) == ["revision", "requests"])
        let rows = try #require(object["requests"] as? [[String: Any]])
        try #require(rows.count == 2)
        #expect(rows[0]["id"] as? String == Self.id.uuidString)
        #expect(rows[0]["device"] as? String == "PHONE")
        #expect(rows[0]["device_name"] as? String == "Test iPhone")
        #expect(rows[0]["kind"] as? String == "passcode")
        #expect(rows[0]["asked_by"] is NSNull)
        #expect(rows[0]["waiting"] as? Bool == false)
        #expect(rows[0]["working"] as? Bool == false)
        #expect((rows[0]["passcode"] as? [String: Any])?["saved"] as? String == "not_allowed")
        #expect((rows[0]["passcode"] as? [String: Any])?["can_remember"] as? Bool == true)
        #expect(rows[1]["device"] is NSNull)
        #expect(rows[1]["device_name"] is NSNull)
        #expect(rows[1]["asked_by"] as? String == "Test Agent")
        #expect(rows[1]["passcode"] is NSNull)
    }

    @Test func aWaitReturnsOnceTheListIsAnother() async throws {
        let list = List()
        let requests = Self.requests(list)
        let seen = try Self.revision(try await requests.run(Self.call(#"{"action":"wait"}"#)))
        let wait = Task { try await requests.run(Self.call(#"{"action":"wait","seen":"\#(seen)"}"#)) }
        while list.state.withLock({ $0.readings }) < 2 { await Task.yield() }
        // A change that leaves the list as it was is none.
        list.set([])
        while list.state.withLock({ $0.readings }) < 3 { await Task.yield() }
        list.set([Self.passcode()])
        let output = try await wait.value
        #expect(try Self.revision(output) != seen)
        #expect((try Self.object(output)["requests"] as? [Any])?.count == 1)
    }

    @Test func aChangeRightAfterTheListIsReadIsNotMissed() async throws {
        let list = List()
        let requests = Self.requests(list)
        let seen = try Self.revision(try await requests.run(Self.call(#"{"action":"wait"}"#)))
        list.state.withLock { $0.afterReading = { list.set([Self.passcode()]) } }
        let output = try await requests.run(Self.call(#"{"action":"wait","seen":"\#(seen)"}"#))
        #expect(try Self.revision(output) != seen)
    }

    @Test func aQuietWaitEndsWithTheSameRevisionAndACancelledOneAtOnce() async throws {
        let list = List([Self.passcode()])
        let short = Self.requests(list, longestWait: .milliseconds(50))
        let seen = try Self.revision(try await short.run(Self.call(#"{"action":"wait"}"#)))
        #expect(try Self.revision(try await short.run(Self.call(#"{"action":"wait","seen":"\#(seen)"}"#))) == seen)

        let long = Self.requests(list, longestWait: .seconds(3600))
        let now = try Self.revision(try await long.run(Self.call(#"{"action":"wait"}"#)))
        let wait = Task { try await long.run(Self.call(#"{"action":"wait","seen":"\#(now)"}"#)) }
        try await Task.sleep(for: .milliseconds(50))
        wait.cancel()
        await #expect(throws: (any Error).self) { try await wait.value }
    }

    @Test func aPageWatchesFromItsWaitUntilAWhileAfterIt() async throws {
        let watch = RequestWatch(grace: .milliseconds(300))
        let list = List()
        let requests = Self.requests(list, longestWait: .milliseconds(500), watch: watch)
        #expect(!requests.isWatched)
        let seen = try Self.revision(try await requests.run(Self.call(#"{"action":"wait"}"#)))
        #expect(requests.isWatched)
        let wait = Task { try await requests.run(Self.call(#"{"action":"wait","seen":"\#(seen)"}"#)) }
        try await Task.sleep(for: .milliseconds(400))
        // Longer than the grace, but the page is still waiting.
        #expect(requests.isWatched)
        _ = try await wait.value
        try await watch.untilUnwatched()
        #expect(!requests.isWatched)
    }

    @Test(arguments: [
        "", "[]", "{}", #"{"action":"look"}"#, #"{"action":"wait","seen":7}"#, #"{"action":"wait","device":"PHONE"}"#,
        #"{"action":"answer","id":"ID"}"#, #"{"action":"answer","id":"ID","answer":"cancelled"}"#,
        #"{"action":"answer","id":"4321","answer":"done"}"#, #"{"action":"answer","id":"ID","answer":"done","code":"4321"}"#,
        #"{"action":"enter","id":"ID"}"#, #"{"action":"enter","id":"ID","code":""}"#, #"{"action":"enter","id":"ID","code":4321}"#,
        #"{"action":"enter","id":"ID","code":"4321","remember":1}"#, #"{"action":"enter","id":"ID","code":"4321","remember":"yes"}"#,
        #"{"action":"enter","id":"ID","code":"4321","remember":null}"#, #"{"action":"enter","id":"ID","code":"4321","name":"x"}"#,
        #"{"action":"enter","id":"ID","code":"LONG"}"#, #"{"action":"saved","id":"ID","code":"4321"}"#,
    ])
    func anythingElseIsRefusedWithoutRepeatingIt(_ arguments: String) async {
        let list = List([Self.passcode(saved: .withoutTouchID)])
        let arguments = arguments.replacingOccurrences(of: "ID", with: Self.id.uuidString)
            .replacingOccurrences(of: "LONG", with: String(repeating: "4", count: 129))
        #expect(await Self.refusal(Self.requests(list), arguments) == "The request is not valid.")
        #expect(list.state.withLock { $0.typed.isEmpty && $0.savedUses == 0 && $0.answers.isEmpty })
    }

    @Test func aCallThatNamesADeviceIsRefused() async {
        #expect(await Self.refusal(Self.requests(List()), #"{"action":"wait"}"#, on: "PHONE") == "The request is not valid.")
    }

    @Test func anAnswerTakesTheRequestOffTheList() async throws {
        let list = List([Self.passcode()])
        let requests = Self.requests(list)
        let arguments = #"{"action":"answer","id":"\#(Self.id.uuidString)","answer":"declined"}"#
        let object = try Self.object(try await requests.run(Self.call(arguments)))
        #expect((object["requests"] as? [Any])?.isEmpty == true)
        #expect(object["result"] == nil)
        #expect(list.state.withLock { $0.answers } == [.declined])
        #expect(await Self.refusal(requests, arguments) == "This request is no longer open.")
    }

    @Test func aCodeIsSentOnceAndSaysWhetherItWasKept() async throws {
        let list = List([Self.passcode()])
        let requests = Self.requests(list)
        // The reply includes a decimal revision based on the current time.
        // A digits-only suffix can match that revision by chance.
        let suffix = "q7z2"
        let arguments = #"{"action":"enter","id":"\#(Self.id.uuidString)","code":"pass-\#(suffix)","remember":true}"#
        var output = try await requests.run(Self.call(arguments))
        #expect(try Self.object(output)["result"] as? String == "accepted")
        #expect(!output.text.contains(suffix))
        #expect(list.state.withLock { $0.typed.map(\.count) } == [9])
        #expect(list.state.withLock { $0.typed.map(\.remembering) } == [true])

        list.state.withLock { $0.outcome = .doneNotSaved }
        output = try await requests.run(Self.call(arguments))
        #expect(try Self.object(output)["result"] as? String == "accepted_not_saved")
        #expect(!output.text.contains(suffix))
        #expect(list.state.withLock { $0.typed.map(\.count) } == [9, 9])
        #expect(list.state.withLock { $0.typed.map(\.remembering) } == [true, true])

        list.state.withLock { $0.outcome = .failed("That passcode didn’t work.") }
        #expect(await Self.refusal(requests, arguments) == "That passcode didn’t work.")
    }

    @Test func aCodeIsNotSentWhereItCannotBe() async {
        let enter = #"{"action":"enter","id":"\#(Self.id.uuidString)","code":"4321","remember":true}"#
        let turn = PersonRequest(id: Self.id, kind: .unlock, title: "Unlock needed", message: "Unlock it", isWaiting: true)
        for request in [turn, Self.passcode(isWorking: true), Self.passcode(canRemember: false)] {
            let list = List([request])
            let refusal = await Self.refusal(Self.requests(list), enter)
            #expect(refusal?.contains("4321") == false)
            #expect(list.state.withLock { $0.typed.isEmpty })
        }
    }

    @Test func aSavedPasscodeIsUsedOnlyWhereBrowsersMay() async throws {
        let saved = #"{"action":"saved","id":"\#(Self.id.uuidString)"}"#
        for offer in [PersonRequest.PasscodeOffer.Saved.none, .withoutTouchID] {
            let list = List([Self.passcode(saved: offer)])
            #expect(await Self.refusal(Self.requests(list), saved) != nil)
            #expect(list.state.withLock { $0.savedUses } == 0)
        }
        let list = List([Self.passcode(saved: .withoutTouchID)])
        let everyone = Self.requests(list, access: SavedPasscodeAccess(allowsAll: { true }))
        #expect(try Self.object(try await everyone.run(Self.call(saved)))["result"] as? String == "accepted")
        #expect(list.state.withLock { $0.savedUses == 1 && $0.allowed })

        // Behind Touch ID, the finger at the Mac is what allows it.
        let guarded = List([Self.passcode(saved: .touchID, canRemember: false)])
        let output = try await Self.requests(guarded).run(Self.call(saved))
        #expect(try Self.object(output)["result"] as? String == "accepted")
        #expect(Self.saved(output) == "touch_id")
        #expect(guarded.state.withLock { $0.savedUses == 1 && !$0.allowed })
    }

    private static func saved(_ output: RemoteToolOutput) -> String? {
        let rows = (try? object(output))?["requests"] as? [[String: Any]]
        return (rows?.first?["passcode"] as? [String: Any])?["saved"] as? String
    }

    /// Remember passcode, then use it: the browser that had the passcode, and no other.
    @Test func theBrowserInWhichThePasscodeWasRememberedMayUseIt() async throws {
        let list = List([Self.passcode(saved: .withoutTouchID)])
        let access = SavedPasscodeAccess()
        let requests = Self.requests(list, access: access)
        let wait = #"{"action":"wait"}"#, saved = #"{"action":"saved","id":"\#(Self.id.uuidString)"}"#
        func enter(_ remember: Bool) -> RemoteToolCall {
            Self.call(#"{"action":"enter","id":"\#(Self.id.uuidString)","code":"4321","remember":\#(remember)}"#)
        }
        let first = try await requests.run(Self.call(wait))
        #expect(Self.saved(first) == "not_allowed")

        // One that did not work, one not saved, and one not to be remembered.
        for (outcome, remember) in [(DeviceAutomation.Outcome.rejected, true), (.doneNotSaved, true), (.done, false)] {
            list.state.withLock { $0.outcome = outcome }
            _ = try? await requests.run(enter(remember))
            #expect(!access.allows("browser-1", on: "PHONE"))
        }

        let entered = try await requests.run(enter(true))
        #expect(Self.saved(entered) == "available")
        #expect(try Self.revision(entered) != Self.revision(first))
        #expect(try Self.object(try await requests.run(Self.call(saved)))["result"] as? String == "accepted")
        #expect(Self.saved(try await requests.run(Self.call(wait, by: "browser-2"))) == "not_allowed")
        await #expect(throws: RemoteToolRefusal.self) { try await requests.run(Self.call(saved, by: "browser-2")) }
        #expect(list.state.withLock { $0.savedUses } == 1)

        access.revoke(device: "PHONE")
        #expect(Self.saved(try await requests.run(Self.call(wait))) == "not_allowed")
    }

    // MARK: A host's list

    @MainActor private final class HostList: PersonRequestList {
        var openRequests: [OpenPersonRequest] = []
        var answered: [UUID: HandoffOutcome] = [:]
        nonisolated func changes() -> AsyncStream<Void> { AsyncStream { _ in } }
        func raise(_ request: HandoffRequest, title: String) -> UUID {
            openRequests.append(OpenPersonRequest(request: request, title: title, isWaiting: false, isEntering: false))
            return request.id
        }
        func withdraw(_ id: UUID) { openRequests.removeAll { $0.request.id == id } }
        func answer(_ id: UUID, with outcome: HandoffOutcome) {
            answered[id] = outcome
            withdraw(id)
        }
        func beginEntering(_ id: UUID) -> HandoffRequest? {
            guard let index = openRequests.firstIndex(where: { $0.request.id == id }), !openRequests[index].isEntering else { return nil }
            openRequests[index].isEntering = true
            return openRequests[index].request
        }
        func endEntering(_ id: UUID) {
            guard let index = openRequests.firstIndex(where: { $0.request.id == id }) else { return }
            openRequests[index].isEntering = false
        }
    }

    private struct Nobody: HandoffProvider {
        func requestUser(_ request: HandoffRequest) async -> HandoffOutcome { .declined }
    }

    private static func registry(_ platform: DevicePlatform = .iOS, _ kind: DeviceKind = .physical) async -> (DeviceRegistry, DeviceDescriptor) {
        var device = FakeBackend.sampleDevices(backendID: "fake")[0]
        device.kind = kind
        device.platform = platform
        device.state = .booted
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        await registry.refresh()
        return (registry, device)
    }

    @Test func tetherTypesIntoAPromptAndOnAnEmulatorsLockScreen() async {
        let (_, phone) = await Self.registry()
        let (_, emulator) = await Self.registry(.android, .emulator)
        let (_, simulator) = await Self.registry(.iOS, .simulator)
        let prompt = HandoffRequest(deviceID: phone.id, reason: .authentication, message: "The device shows “Enter Passcode”.")
        let locked = HandoffRequest(deviceID: phone.id, reason: .deviceLocked, message: "Unlock it")
        #expect(HostPersonRequests.action(for: prompt, on: phone) == .passcodePrompt)
        #expect(HostPersonRequests.action(for: prompt, on: emulator) == .passcodePrompt)
        #expect(HostPersonRequests.action(for: prompt, on: simulator) == nil)
        // The page has its own keypad for a locked iPhone.
        #expect(HostPersonRequests.action(for: locked, on: phone) == nil)
        #expect(HostPersonRequests.action(for: locked, on: emulator) == .unlock)
    }

    @Test @MainActor func aPasscodeFromThePageAnswersTheRequestOnlyWhenItWorked() async throws {
        let (registry, phone) = await Self.registry()
        let unlocker = FakeUnlocker(locked: false, correct: "1357", showingEntry: true)
        let allowed = Mutex(false)
        let store = InMemoryPasscodeStore()
        let automation = DeviceAutomation(
            mode: .ask, store: store, person: Nobody(), unlockers: { _ in unlocker },
            entry: { PasscodeEntry(unlocker: $0, settleTimeout: .milliseconds(30), checkInterval: .milliseconds(5)) { _ in } }
        )
        let list = HostList()
        let requests = HostPersonRequests(
            registry: registry, list: list,
            passcodes: AutomationPasscodes(automation: automation)
        )
        let id = list.raise(HandoffRequest(deviceID: phone.id, reason: .authentication, message: "The device shows “Enter Passcode”."),
                            title: "Passcode needed")
        var open = await requests.open()
        #expect(open.first?.kind == .passcode)
        #expect(open.first?.deviceName == phone.name)
        #expect(open.first?.passcode == .init(canRemember: true, saved: .none))

        let wrong = await requests.enterPasscode(try #require(Passcode("9999")), for: id, remembering: true)
        #expect(wrong != .done)
        #expect(list.answered.isEmpty)
        #expect(list.openRequests.first?.isEntering == false)
        #expect(!automation.hasPasscode(for: phone.id))

        #expect(await requests.enterPasscode(try #require(Passcode("1357")), for: id, remembering: true) == .done)
        #expect(list.answered[id] == .done)
        #expect(unlocker.typed == ["9999", "1357"])

        unlocker.showPrompt()
        let again = list.raise(HandoffRequest(deviceID: phone.id, reason: .authentication, message: "The device shows “Enter Passcode”."),
                               title: "Passcode needed")
        open = await requests.open()
        #expect(open.first?.passcode?.saved == .withoutTouchID)
        let isAllowed: @Sendable () -> Bool = { allowed.withLock { $0 } }
        #expect(await requests.useSavedPasscode(for: again, by: "Test Browser", allowingWithoutTouchID: isAllowed) != .done)
        #expect(unlocker.typed.count == 2)
        allowed.withLock { $0 = true }
        #expect(await requests.useSavedPasscode(for: again, by: "Test Browser", allowingWithoutTouchID: isAllowed) == .done)
        #expect(unlocker.typed == ["9999", "1357", "1357"])
    }

    private struct Keypad: RequestPasscodes {
        let saved: PersonRequest.PasscodeOffer.Saved
        func offer(for device: DeviceDescriptor) async -> PersonRequest.PasscodeOffer { .init(canRemember: false, saved: saved) }
        func enter(
            _ passcode: Passcode, for action: DeviceAutomation.Action, on device: DeviceDescriptor, remembering: Bool
        ) async -> DeviceAutomation.Outcome { .unsupported }
        func useSaved(
            for action: DeviceAutomation.Action, on device: DeviceDescriptor, by client: String?,
            allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceAutomation.Outcome { .failed("the keypad’s, for \(client ?? "the person")") }
    }

    /// One passcode a device: what the Unlock keypad saved also answers a prompt.
    @Test func theKeypadsPasscodeIsUsedWhereAutomationHasNone() async throws {
        let (_, phone) = await Self.registry()
        let unlocker = FakeUnlocker(locked: false, correct: "1357", showingEntry: true)
        let automation = DeviceAutomation(
            mode: .ask, store: InMemoryPasscodeStore(), person: Nobody(), unlockers: { _ in unlocker },
            entry: { PasscodeEntry(unlocker: $0, settleTimeout: .milliseconds(30), checkInterval: .milliseconds(5)) { _ in } }
        )
        #expect(await AutomationPasscodes(automation: automation).offer(for: phone) == .init(canRemember: true, saved: .none))
        #expect(await AutomationPasscodes(automation: automation, keypad: Keypad(saved: .withoutTouchID)).offer(for: phone)
            == .init(canRemember: true, saved: .withoutTouchID))
        let passcodes = AutomationPasscodes(automation: automation, keypad: Keypad(saved: .touchID))
        #expect(await passcodes.offer(for: phone) == .init(canRemember: false, saved: .touchID))
        let used = await passcodes.useSaved(for: .passcodePrompt, on: phone, by: "Test Browser", allowingWithoutTouchID: { false })
        #expect(used == .failed("the keypad’s, for Test Browser"))

        try automation.savePasscode(try #require(Passcode("1357")), for: phone.id, deviceName: phone.name)
        #expect(await passcodes.offer(for: phone) == .init(canRemember: true, saved: .withoutTouchID))
        #expect(await passcodes.useSaved(for: .passcodePrompt, on: phone, by: nil, allowingWithoutTouchID: { true }) == .done)
        #expect(unlocker.typed == ["1357"])
    }
}
