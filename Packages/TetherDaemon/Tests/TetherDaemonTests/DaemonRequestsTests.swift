import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherDaemonCore
@testable import TetherHost
import TetherPhysical

/// The requests `tether serve` keeps, at its terminal and on a paired page.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct DaemonRequestsTests {
    private static func handoff(
        interactive: Bool, watch: RequestWatch? = nil, unlock: DaemonHandoff.Unlock? = nil
    ) -> DaemonHandoff {
        DaemonHandoff(interactive: interactive, output: DaemonOutput(json: true), unlock: unlock, watch: watch, pause: .zero) { _ in
            "Test iPhone"
        }
    }

    private static func prompt(_ device: DeviceID = "PHONE") -> HandoffRequest {
        HandoffRequest(deviceID: device, reason: .authentication, message: "The device shows “Enter Passcode”.")
    }

    @Test func thePageAnswersARequestAtTheTerminalToo() async throws {
        let handoff = Self.handoff(interactive: true)
        let first = HandoffRequest(message: "Sign in"), second = HandoffRequest(message: "Pay")
        let signIn = Task { await handoff.requestUserIfAttended(first) }
        while handoff.openRequests.count < 1 { await Task.yield() }
        let pay = Task { await handoff.requestUserIfAttended(second) }
        while handoff.openRequests.count < 2 { await Task.yield() }
        #expect(handoff.openRequests.map(\.request.id) == [first.id, second.id])
        #expect(handoff.openRequests.map(\.isWaiting) == [true, true])

        handoff.answer(second.id, with: .declined)
        #expect(await pay.value == .declined)
        #expect(await handoff.answer(""))
        #expect(await signIn.value == .done)
    }

    /// Return, typed as a page answers the request on the terminal, does not answer the next one.
    @Test func aLineTypedForARequestThatWentDoesNotAnswerTheNext() async throws {
        let time = Mutex(ContinuousClock.now)
        let handoff = DaemonHandoff(
            interactive: true, output: DaemonOutput(json: true),
            now: { time.withLock { $0 } }, pause: .milliseconds(300))
        let first = HandoffRequest(message: "Sign in"), second = HandoffRequest(message: "Pay")
        let signIn = Task { await handoff.requestUserIfAttended(first) }
        while handoff.openRequests.count < 1 { await Task.yield() }
        let pay = Task { await handoff.requestUserIfAttended(second) }
        while handoff.openRequests.count < 2 { await Task.yield() }
        handoff.answer(first.id, with: .done)
        #expect(await signIn.value == .done)
        time.withLock { $0 += .milliseconds(299) }
        #expect(await handoff.answer(""))
        #expect(await handoff.answer("decline"))
        #expect(await handoff.answer("y") == false)
        #expect(handoff.openRequests.map(\.request.id) == [second.id])
        time.withLock { $0 += .milliseconds(1) }
        #expect(await handoff.answer(""))
        #expect(await pay.value == .done)
    }

    @Test func aPromptTakesItsTurnAtTheTerminalAndGoesOnItsOwn() async throws {
        let handoff = Self.handoff(interactive: true)
        let changes = handoff.changes()
        let id = handoff.raise(Self.prompt(), title: "Passcode needed")
        var iterator = changes.makeAsyncIterator()
        #expect(await iterator.next() != nil)
        #expect(handoff.openRequests.first?.isWaiting == false)
        handoff.withdraw(id)
        #expect(handoff.openRequests.isEmpty)
        #expect(await handoff.answer("") == false)

        handoff.raise(Self.prompt(), title: "Passcode needed")
        #expect(await handoff.answer("decline"))
        #expect(handoff.openRequests.isEmpty)
    }

    @Test func withoutATerminalAWatchingPageIsAskedUntilItGoes() async throws {
        let watch = RequestWatch(grace: .milliseconds(200))
        let handoff = Self.handoff(interactive: false, watch: watch)
        #expect(await handoff.requestUserIfAttended(HandoffRequest(message: "Sign in")) == nil)

        watch.begin()
        let request = HandoffRequest(message: "Sign in")
        let answered = Task { await handoff.requestUserIfAttended(request) }
        while handoff.openRequests.isEmpty { await Task.yield() }
        handoff.answer(request.id, with: .done)
        #expect(await answered.value == .done)

        let left = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Pay")) }
        while handoff.openRequests.isEmpty { await Task.yield() }
        handoff.raise(Self.prompt(), title: "Passcode needed")
        // As long as the page waits, so does the agent.
        try await Task.sleep(for: .milliseconds(300))
        #expect(handoff.openRequests.count == 2)
        watch.end()
        #expect(await left.value == nil)
        #expect(handoff.openRequests.map(\.isWaiting) == [false])
    }

    @Test func aClosedTerminalLeavesTheRequestToThePageAndAStopDoesNot() async throws {
        let watch = RequestWatch()
        watch.begin()
        let handoff = Self.handoff(interactive: true, watch: watch)
        let task = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Sign in")) }
        while handoff.openRequests.isEmpty { await Task.yield() }
        handoff.close()
        #expect(handoff.openRequests.count == 1)
        #expect(await handoff.answer("") == false)
        handoff.stop()
        #expect(await task.value == nil)
        #expect(await handoff.requestUserIfAttended(HandoffRequest(message: "Pay")) == nil)
    }

    @Test func anAgentThatGoesAwayTakesItsRequestAlong() async {
        let handoff = Self.handoff(interactive: true)
        let task = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Sign in")) }
        while handoff.openRequests.isEmpty { await Task.yield() }
        task.cancel()
        #expect(await task.value == .cancelled)
        #expect(handoff.openRequests.isEmpty)
    }

    @Test func oneEntryAtATimeOnADevice() {
        let handoff = Self.handoff(interactive: false)
        let first = handoff.raise(Self.prompt(), title: "Passcode needed")
        let second = handoff.raise(Self.prompt(), title: "Passcode needed")
        let other = handoff.raise(Self.prompt("OTHER"), title: "Passcode needed")
        #expect(handoff.beginEntering(first) != nil)
        #expect(handoff.beginEntering(first) == nil)
        #expect(handoff.beginEntering(second) == nil)
        #expect(handoff.beginEntering(other) != nil)
        handoff.endEntering(first)
        #expect(handoff.beginEntering(second) != nil)
    }

    /// The prompt goes as soon as it took the code, while the code is still being saved.
    @Test func thePasscodeOfAPromptIsTypedAtTheTerminalToo() async throws {
        let actions = Mutex<[TerminalUnlock.Action]>([])
        let list = Mutex<DaemonHandoff?>(nil)
        let handoff = Self.handoff(interactive: true, unlock: { action, device in
            actions.withLock { $0.append(action) }
            guard let handoff = list.withLock({ $0 }), let id = await handoff.passcodePrompt(on: device) else { return false }
            #expect(await handoff.beginEntering(id) != nil)
            await handoff.withdraw(id)
            #expect(!Task.isCancelled)
            return true
        })
        list.withLock { $0 = handoff }
        handoff.raise(Self.prompt(), title: "Passcode needed")
        #expect(await handoff.answer("remember"))
        #expect(handoff.openRequests.isEmpty)
        // Another prompt takes no passcode.
        handoff.raise(HandoffRequest(deviceID: "PHONE", reason: .authentication, message: "Confirm with Face ID."), title: "Face ID needed")
        #expect(await handoff.answer("enter") == false)
        #expect(actions.withLock { $0 } == [.remember])
        list.withLock { $0 = nil }
    }

    // MARK: Passcodes

    private final class Saved: KeypadPasscodeStore {
        struct State {
            var status = MirrorPasscode.Status.missing
            var code = "1357"
            var mayTry = true
            var saves: [Bool] = []
            var tries: [MirrorPasscode.TryResult] = []
        }
        let state = Mutex(State())
        func status(_ id: DeviceID) async -> MirrorPasscode.Status { state.withLock { $0.status } }
        func load(_ id: DeviceID, name: String, client: String?, allowingWithoutTouchID: Bool) async throws -> Passcode {
            try #require(Passcode(state.withLock { $0.code }))
        }
        func save(_ value: Passcode, for id: DeviceID, name: String, requiringTouchID: Bool) async throws {
            state.withLock {
                $0.saves.append(requiringTouchID)
                $0.status = .savedWithoutTouchID
            }
        }
        func beginTry(_ id: DeviceID, isPersonAsking: Bool) async -> Bool { state.withLock { $0.mayTry } }
        func endTry(_ id: DeviceID, _ result: MirrorPasscode.TryResult) async { state.withLock { $0.tries.append(result) } }
    }

    private static let phone: DeviceDescriptor = {
        var phone = FakeBackend.sampleDevices(backendID: "fake")[0]
        phone.kind = .physical
        phone.platform = .iOS
        return phone
    }()

    private static func passcodes(
        _ saved: Saved?, _ unlocker: FakeUnlocker, settleTimeout: Duration = .milliseconds(30)
    ) -> KeypadPasscodes {
        KeypadPasscodes(store: saved, unlockers: { _ in unlocker }) {
            var entry = PasscodeEntry(unlocker: $0, settleTimeout: settleTimeout, checkInterval: .milliseconds(5)) { _ in }
            entry.closingTime = .zero
            return entry
        }
    }

    private static func useSaved(_ passcodes: KeypadPasscodes, allowed: Bool = true) async -> DeviceAutomation.Outcome {
        await passcodes.useSaved(for: .passcodePrompt, on: phone, by: "Test Browser", allowingWithoutTouchID: { allowed })
    }

    @Test func theOfferSaysWhatIsSavedAndHow() async {
        let saved = Saved(), unlocker = FakeUnlocker()
        let passcodes = Self.passcodes(saved, unlocker)
        #expect(await passcodes.offer(for: Self.phone) == .init(canRemember: true, saved: .none))
        saved.state.withLock { $0.status = .savedWithoutTouchID }
        #expect(await passcodes.offer(for: Self.phone) == .init(canRemember: true, saved: .withoutTouchID))
        saved.state.withLock { $0.status = .saved }
        #expect(await passcodes.offer(for: Self.phone) == .init(canRemember: false, saved: .touchID))
        saved.state.withLock { $0.status = .unavailable }
        #expect(await passcodes.offer(for: Self.phone) == .init(canRemember: false, saved: .none))
        #expect(await Self.passcodes(nil, unlocker).offer(for: Self.phone) == .init(canRemember: false, saved: .none))
    }

    @Test func aTypedPasscodeIsKeptOnlyAfterItWorked() async throws {
        let saved = Saved(), unlocker = FakeUnlocker(locked: false, showingEntry: true)
        let passcodes = Self.passcodes(saved, unlocker)
        let wrong = await passcodes.enter(try #require(Passcode("9999")), for: .passcodePrompt, on: Self.phone, remembering: true)
        #expect(wrong != .done)
        #expect(saved.state.withLock { $0.saves.isEmpty })
        #expect(await passcodes.enter(try #require(Passcode("1357")), for: .passcodePrompt, on: Self.phone, remembering: true) == .done)
        #expect(saved.state.withLock { $0.saves } == [false])
        #expect(unlocker.typed == ["9999", "1357"])

        unlocker.showPrompt()
        let unkept = await Self.passcodes(nil, unlocker).enter(try #require(Passcode("1357")), for: .passcodePrompt, on: Self.phone, remembering: true)
        #expect(unkept == .doneNotSaved)
    }

    @Test func aSavedPasscodeIsTriedOnceAndItsResultNoted() async {
        let saved = Saved(), unlocker = FakeUnlocker(locked: false, showingEntry: true)
        saved.state.withLock { $0.status = .savedWithoutTouchID }
        #expect(await Self.useSaved(Self.passcodes(saved, unlocker), allowed: false) != .done)
        #expect(unlocker.typed.isEmpty)

        let passcodes = Self.passcodes(saved, unlocker)
        #expect(await Self.useSaved(passcodes) == .done)
        unlocker.showPrompt()
        saved.state.withLock { $0.code = "9999" }
        #expect(await Self.useSaved(passcodes) != .done)
        #expect(saved.state.withLock { $0.tries } == [.unlocked, .unconfirmed])
        #expect(unlocker.typed == ["1357", "9999"])

        saved.state.withLock { $0.mayTry = false }
        #expect(await Self.useSaved(passcodes) != .done)
        #expect(unlocker.typed.count == 2)
    }

    /// Someone cancels the prompt on the device: it goes, but it never took the passcode.
    @Test func aCancelledPromptNeitherSavesNorConfirmsAPasscode() async throws {
        let saved = Saved(), unlocker = FakeUnlocker(locked: false, showingEntry: true)
        // The fake dismisses the prompt on a fixed reading. Give those readings the normal
        // settling window even when the runner suspends the test between them.
        let passcodes = Self.passcodes(saved, unlocker, settleTimeout: .seconds(5))
        unlocker.cancelPrompt(afterReadings: 2)
        let typed = await passcodes.enter(try #require(Passcode("9999")), for: .passcodePrompt, on: Self.phone, remembering: true)
        #expect(typed == .doneNotSaved)
        #expect(saved.state.withLock { $0.saves.isEmpty && $0.tries.isEmpty })

        saved.state.withLock {
            $0.status = .savedWithoutTouchID
            $0.code = "9999"
        }
        unlocker.showPrompt()
        unlocker.cancelPrompt(afterReadings: 2)
        #expect(await Self.useSaved(passcodes) == .done)
        #expect(saved.state.withLock { $0.tries } == [.unconfirmed])
        #expect(saved.state.withLock { $0.saves.isEmpty })
        #expect(unlocker.typed == ["9999", "9999"])
    }

    @Test func aSavedPasscodeThatNeverLeftCountsAsNoTry() async {
        let saved = Saved(), unlocker = FakeUnlocker(locked: false, showingEntry: true)
        saved.state.withLock { $0.status = .savedWithoutTouchID }
        unlocker.failBeforeTyping(true)
        #expect(await Self.useSaved(Self.passcodes(saved, unlocker)) != .done)
        #expect(saved.state.withLock { $0.tries } == [.notSent])
    }
}
