import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting

/// Records the requests that reach the person and answers them one way.
final class RecordingPerson: HandoffProvider {
    private let requests = Mutex<[HandoffRequest]>([])
    let outcome: HandoffOutcome

    init(_ outcome: HandoffOutcome = .done) {
        self.outcome = outcome
    }

    var asked: [HandoffRequest] { requests.withLock { $0 } }

    func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
        requests.withLock { $0.append(request) }
        return outcome
    }
}

private let secret = "1357"
private let pixel = DeviceID("TetherTest-Pixel")

private func emulator(_ id: DeviceID = pixel) -> DeviceDescriptor {
    DeviceDescriptor(
        id: id, name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "10", modelName: "Pixel 5",
        state: .booted, backendID: "fake")
}

private func quickEntry(_ unlocker: any DeviceUnlocker) -> PasscodeEntry {
    var entry = PasscodeEntry(unlocker: unlocker, settleTimeout: .milliseconds(30), checkInterval: .milliseconds(5)) { _ in }
    // A prompt that took the passcode is gone at the first look.
    entry.closingTime = .zero
    return entry
}

/// A Keychain that does not let go of what it holds.
private struct StickyStore: PasscodeStore {
    let inner = InMemoryPasscodeStore()
    func saved() throws -> [SavedPasscode] { inner.saved() }
    func passcode(for deviceID: DeviceID) throws -> Passcode? { inner.passcode(for: deviceID) }
    func save(_ passcode: Passcode, for deviceID: DeviceID, deviceName: String) throws {
        inner.save(passcode, for: deviceID, deviceName: deviceName)
    }
    func remove(_ deviceID: DeviceID) throws { throw DeviceError.operationFailed("The Keychain did not answer.") }
}

private func makeAutomation(
    _ mode: AutomationMode, unlocker: FakeUnlocker?, saved: String? = secret, person: RecordingPerson = RecordingPerson()
) -> (DeviceAutomation, InMemoryPasscodeStore) {
    let store = InMemoryPasscodeStore()
    if let saved, let passcode = Passcode(saved) { store.save(passcode, for: pixel, deviceName: "Test Pixel") }
    let automation = DeviceAutomation(
        mode: mode, store: store, person: person, unlockers: { id in id == pixel ? unlocker : nil }, entry: quickEntry
    )
    return (automation, store)
}

@Suite struct PasscodeTests {
    @Test func neverShowsItsText() {
        let passcode = Passcode(secret)!
        var dumped = ""
        dump(passcode, to: &dumped)
        let shown = [
            "\(passcode)", String(describing: passcode), String(reflecting: passcode), dumped,
            "\(Mirror(reflecting: passcode).children.map { "\($0.label ?? ""): \($0.value)" })",
            "\([passcode])", "\(Optional(passcode) as Any)",
        ]
        for text in shown { #expect(!text.contains(secret), "\(text)") }
        #expect(passcode.withText { $0 } == secret)
    }

    @Test func refusesEmptyAndMultilinePasscodes() {
        #expect(Passcode("") == nil)
        #expect(Passcode("12\n34") == nil)
        #expect(Passcode("1234")?.isNumeric == true)
        #expect(Passcode("abc123")?.isNumeric == false)
        for typeable in ["1", "01234567", "Lake side-7!", String(repeating: "4", count: 128)] {
            #expect(Passcode(typeable)?.isTypeableOnLockScreen == true)
        }
        for other in ["pässword", "a\tb", "٣٣٣٣", String(repeating: "4", count: 129)] {
            #expect(Passcode(other)?.isTypeableOnLockScreen == false)
        }
        #expect(["1234", "123456"].allSatisfy { Passcode($0)?.isTakenAtLastDigit == true })
        #expect(["12345", "12345678", "abcd", "12a456"].allSatisfy { Passcode($0)?.isTakenAtLastDigit == false })
    }

    @Test func theInMemoryStoreSavesListsAndForgets() {
        let store = InMemoryPasscodeStore()
        store.save(Passcode("1111")!, for: "B", deviceName: "Zed Phone")
        store.save(Passcode("2222")!, for: "A", deviceName: "Alpha Pixel")
        #expect(store.saved().map(\.deviceName) == ["Alpha Pixel", "Zed Phone"])
        #expect(store.passcode(for: "A")?.withText { $0 } == "2222")
        store.remove("A")
        #expect(store.passcode(for: "A") == nil)
        #expect(store.saved().map(\.deviceID) == ["B"])
    }
}

@Suite struct PasscodeEntryTests {
    @Test func unlocksALockedDeviceAfterSeeingItsEntry() async {
        let unlocker = FakeUnlocker()
        #expect(await quickEntry(unlocker).unlock(with: Passcode(secret)!) == .accepted)
        #expect(unlocker.wakeCount == 1)
        #expect(unlocker.typed == [secret])
        #expect(unlocker.locked == false)
    }

    @Test func typesNothingOnAnUnlockedDevice() async {
        let unlocker = FakeUnlocker(locked: false)
        #expect(await quickEntry(unlocker).unlock(with: Passcode(secret)!) == .notLocked)
        #expect(unlocker.typed.isEmpty)
    }

    @Test func typesNothingWhenTheLockScreenEntryNeverShows() async {
        // An app's screen stays: Tether never types into it.
        let unlocker = FakeUnlocker(entryAppears: false)
        #expect(await quickEntry(unlocker).unlock(with: Passcode(secret)!) == .noEntry)
        #expect(unlocker.typed.isEmpty)
    }

    @Test func typesNothingWhenTheLockStateIsUnknown() async {
        let unlocker = FakeUnlocker(locked: nil)
        guard case .failed = await quickEntry(unlocker).unlock(with: Passcode(secret)!) else {
            Issue.record("expected a failure")
            return
        }
        #expect(unlocker.typed.isEmpty)
    }

    @Test func aWrongPasscodeIsRejectedAfterOneTry() async {
        let unlocker = FakeUnlocker()
        #expect(await quickEntry(unlocker).unlock(with: Passcode("0000")!) == .rejected)
        #expect(unlocker.typed == ["0000"])
    }

    @Test func answersAPasscodePromptOnlyWhileItShows() async {
        let hidden = FakeUnlocker(locked: false)
        #expect(await quickEntry(hidden).answerPrompt(with: Passcode(secret)!) == .noEntry)
        #expect(hidden.typed.isEmpty)
        let prompt = FakeUnlocker(locked: false, showingEntry: true)
        #expect(await quickEntry(prompt).answerPrompt(with: Passcode(secret)!) == .accepted)
        #expect(prompt.typed == [secret])
    }

    /// Someone cancels a prompt that did not take the passcode, or it cannot be read any more:
    /// neither says that the passcode is right.
    @Test func aPromptThatGoesLaterOrTurnsUnclearProvesNothing() async {
        let cancelled = FakeUnlocker(locked: false, showingEntry: true)
        cancelled.cancelPrompt(afterReadings: 2)
        #expect(await quickEntry(cancelled).answerPrompt(with: Passcode("0000")!) == .dismissed)
        let unclear = FakeUnlocker(locked: false, showingEntry: true)
        unclear.isUnclearAfterTyping(true)
        #expect(await quickEntry(unclear).answerPrompt(with: Passcode(secret)!) == .unconfirmed)
    }
}

@Suite struct DeviceAutomationTests {
    private func locked() -> HandoffRequest {
        HandoffRequest(deviceID: pixel, reason: .deviceLocked, message: "Unlock the Pixel.")
    }

    private func passcodePrompt() -> HandoffRequest {
        HandoffRequest(deviceID: pixel, reason: .authentication, message: "The device is asking for its passcode.")
    }

    @Test func readsWhatEachRequestAsksFor() {
        #expect(DeviceAutomation.action(for: locked()) == .unlock)
        #expect(DeviceAutomation.action(for: passcodePrompt()) == .passcodePrompt)
        let never = [
            "Approve the purchase with Face ID.", "Use Touch ID or your passcode.", "Enter your Apple Account password.",
            "Confirm the purchase with your passcode.",
        ]
        for message in never {
            #expect(DeviceAutomation.action(for: HandoffRequest(deviceID: pixel, reason: .authentication, message: message)) == nil)
        }
        #expect(DeviceAutomation.action(for: HandoffRequest(deviceID: pixel, reason: .agentRequest, message: "Unlock it")) == nil)
        #expect(DeviceAutomation.action(for: HandoffRequest(reason: .deviceLocked, message: "Unlock")) == nil)
    }

    @Test func askMeSendsEveryRequestToThePerson() async {
        let unlocker = FakeUnlocker()
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.ask, unlocker: unlocker, person: person)
        #expect(await automation.requestUser(locked()) == .done)
        #expect(await automation.requestUser(passcodePrompt()) == .done)
        #expect(person.asked.count == 2)
        #expect(unlocker.typed.isEmpty)
    }

    @Test func untilQuitAndAlwaysUnlockWithoutAskingThePerson() async {
        for mode in [AutomationMode.untilQuit, .always] {
            let unlocker = FakeUnlocker()
            let person = RecordingPerson()
            let (automation, _) = makeAutomation(mode, unlocker: unlocker, person: person)
            #expect(await automation.requestUser(locked()) == .done)
            #expect(person.asked.isEmpty)
            #expect(unlocker.typed == [secret])
            #expect(unlocker.locked == false)
        }
    }

    @Test func typesIntoThePasscodePromptWhenAllowed() async {
        let unlocker = FakeUnlocker(locked: false, showingEntry: true)
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.always, unlocker: unlocker, person: person)
        #expect(await automation.requestUser(passcodePrompt()) == .done)
        #expect(person.asked.isEmpty)
        #expect(unlocker.typed == [secret])
    }

    @Test func faceIDPurchasesAndAccountsAlwaysGoToThePerson() async {
        let unlocker = FakeUnlocker(locked: false, showingEntry: true)
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.always, unlocker: unlocker, person: person)
        for message in ["Approve with Face ID.", "Confirm the purchase.", "Sign in with your Apple Account password."] {
            _ = await automation.requestUser(HandoffRequest(deviceID: pixel, reason: .authentication, message: message))
        }
        _ = await automation.requestUser(HandoffRequest(deviceID: pixel, reason: .agentRequest, message: "Scan your face"))
        #expect(person.asked.count == 4)
        #expect(unlocker.typed.isEmpty)
    }

    @Test func withoutASavedPasscodeThePersonIsAsked() async {
        let unlocker = FakeUnlocker()
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.always, unlocker: unlocker, saved: nil, person: person)
        #expect(await automation.requestUser(locked()) == .done)
        #expect(person.asked.count == 1)
        #expect(unlocker.typed.isEmpty)
        #expect(await automation.perform(.unlock, on: pixel) == .noPasscode)
    }

    @Test func aDeviceWithoutAnUnlockerGoesToThePerson() async {
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.always, unlocker: nil, person: person)
        #expect(await automation.requestUser(locked()) == .done)
        #expect(person.asked.count == 1)
        #expect(await automation.perform(.unlock, on: pixel) == .unsupported)
    }

    @Test func aWrongPasscodeIsForgottenAfterOneTryAndThePersonIsAsked() async {
        let unlocker = FakeUnlocker(correct: "2468")
        let person = RecordingPerson()
        let (automation, store) = makeAutomation(.always, unlocker: unlocker, person: person)
        let changed = Mutex(0)
        automation.setOnPasscodesChanged { changed.withLock { $0 += 1 } }
        let forgotten = Mutex<[DeviceID]>([])
        automation.setOnPasscodeForgotten { id in forgotten.withLock { $0.append(id) } }
        #expect(await automation.requestUser(locked()) == .done)
        #expect(unlocker.typed == [secret])
        #expect(store.passcode(for: pixel) == nil)
        #expect(forgotten.withLock { $0 } == [pixel])
        #expect(person.asked.count == 1)
        #expect(changed.withLock { $0 } == 1)
        // The next time, nothing is typed: it is never tried twice.
        _ = await automation.requestUser(locked())
        #expect(unlocker.typed == [secret])
        #expect(person.asked.count == 2)
    }

    @Test func anotherPasscodeInItsPlaceForgetsTheOldOne() throws {
        let (automation, _) = makeAutomation(.ask, unlocker: FakeUnlocker(correct: secret), saved: nil)
        let forgotten = Mutex(0)
        automation.setOnPasscodeForgotten { _ in forgotten.withLock { $0 += 1 } }
        // The same one again takes no one's place.
        for (text, times) in [(secret, 1), (secret, 1), ("2468", 2)] {
            try automation.savePasscode(try #require(Passcode(text)), for: pixel, deviceName: "Test Pixel")
            #expect(forgotten.withLock { $0 } == times)
        }
        try automation.forgetPasscode(of: pixel)
        try automation.forgetPasscode(of: pixel)
        #expect(forgotten.withLock { $0 } == 3)
    }

    @Test(arguments: [true, false])
    func aTypedPasscodeIsSavedOnlyOnceTheDeviceTookIt(_ remembers: Bool) async throws {
        let unlocker = FakeUnlocker(correct: secret)
        let (automation, store) = makeAutomation(.ask, unlocker: unlocker, saved: nil)
        let name = remembers ? "Test Pixel" : nil
        let wrong = await automation.perform(.unlock, with: Passcode("0000")!, on: pixel, savingAs: name)
        guard case .failed(let reason) = wrong else { Issue.record("\(wrong)"); return }
        #expect(!reason.contains("0000"))
        #expect(store.saved().isEmpty)
        #expect(await automation.perform(.unlock, with: Passcode(secret)!, on: pixel, savingAs: name) == .done)
        #expect(store.saved().map(\.deviceID) == (remembers ? [pixel] : []))
        #expect(unlocker.typed == ["0000", secret])
    }

    @Test func aPasscodeWithoutAnAnswerIsNotTypedAgainForAnAgent() async throws {
        let unlocker = FakeUnlocker(correct: "2468")
        let person = RecordingPerson(.declined)
        let (automation, store) = makeAutomation(.always, unlocker: unlocker, person: person)
        let request = HandoffRequest(deviceID: pixel, reason: .deviceLocked, message: "Unlock it.")

        // Nothing reached the device: that says nothing about the passcode.
        unlocker.failBeforeTyping(true)
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) != .done)
        unlocker.failBeforeTyping(false)
        #expect(unlocker.typed.isEmpty)

        unlocker.failReadingsAfterTyping(1)
        #expect(await !automation.handles(request))
        #expect(unlocker.typed == [secret])
        #expect(store.saved().count == 1)
        // The next request goes to the person, and so does the next tool.
        #expect(await automation.requestUser(request) == .declined)
        #expect(person.asked.count == 1)
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) != .done)
        #expect(unlocker.typed == [secret])

        // Saved anew, it may be tried; it is right this time.
        try automation.savePasscode(try #require(Passcode("2468")), for: pixel, deviceName: "Test Pixel")
        #expect(await automation.handles(request))
        #expect(unlocker.typed == [secret, "2468"])
    }

    @Test func aPasscodeWhosePromptWasCancelledIsNeitherSavedNorTypedAgain() async throws {
        let unlocker = FakeUnlocker(locked: false, showingEntry: true)
        unlocker.cancelPrompt(afterReadings: 2)
        let (typing, empty) = makeAutomation(.ask, unlocker: unlocker, saved: nil)
        let wrong = try #require(Passcode("0000"))
        // The prompt is gone, so there is nothing left to do; but nobody knows whether this is right.
        #expect(await typing.perform(.passcodePrompt, with: wrong, on: pixel, savingAs: "Test Pixel") == .doneNotSaved)
        #expect(empty.saved().isEmpty)

        let (automation, store) = makeAutomation(.always, unlocker: unlocker, saved: "0000")
        let failed = Mutex<[DeviceID]>([])
        automation.setOnPasscodeFailed { id in failed.withLock { $0.append(id) } }
        unlocker.showPrompt()
        unlocker.cancelPrompt(afterReadings: 2)
        #expect(await automation.perform(.passcodePrompt, on: pixel, isPersonAsking: false) == .done)
        #expect(failed.withLock { $0 } == [pixel])
        #expect(store.saved().count == 1)
        unlocker.showPrompt()
        #expect(await automation.perform(.passcodePrompt, on: pixel, isPersonAsking: false) != .done)
        #expect(unlocker.typed == ["0000", "0000"])
    }

    /// The Unlock keypad keeps its own copy of the passcode: what one learns counts for the other.
    @Test func aPasscodeThatFailedElsewhereIsNotTypedForAnAgent() async throws {
        let unlocker = FakeUnlocker(correct: secret)
        let (automation, _) = makeAutomation(.always, unlocker: unlocker)
        automation.distrustPasscode(of: "TetherTest-Other")
        automation.distrustPasscode(of: pixel)
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) != .done)
        #expect(unlocker.typed.isEmpty)
        // The person may, and then it is seen to work.
        #expect(await automation.perform(.unlock, on: pixel) == .done)
        unlocker.lock()
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) == .done)

        let wrong = FakeUnlocker(correct: "2468")
        let failed = Mutex<[DeviceID]>([])
        let (rejected, _) = makeAutomation(.always, unlocker: wrong)
        rejected.setOnPasscodeFailed { id in failed.withLock { $0.append(id) } }
        #expect(await rejected.perform(.unlock, on: pixel, isPersonAsking: false) == .rejected)
        #expect(failed.withLock { $0 } == [pixel])
    }

    @Test func aWrongPasscodeTheKeychainKeepsIsStillTypedOnce() async throws {
        let unlocker = FakeUnlocker(correct: "2468")
        let store = StickyStore()
        try store.save(try #require(Passcode(secret)), for: pixel, deviceName: "Test Pixel")
        let automation = DeviceAutomation(
            mode: .always, store: store, person: RecordingPerson(.declined), unlockers: { _ in unlocker }, entry: quickEntry
        )
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) == .rejected)
        #expect(automation.hasPasscode(for: pixel))
        #expect(await automation.perform(.unlock, on: pixel, isPersonAsking: false) != .done)
        #expect(unlocker.typed == [secret])
    }

    @Test func twoRequestsAtOnceTypeAWrongPasscodeOnce() async throws {
        let unlocker = FakeUnlocker(correct: "2468")
        let (automation, store) = makeAutomation(.always, unlocker: unlocker, person: RecordingPerson(.declined))
        async let one = automation.perform(.unlock, on: pixel, isPersonAsking: false)
        async let other = automation.perform(.unlock, on: pixel, isPersonAsking: false)
        let outcomes = await [one, other]
        #expect(outcomes.contains(.rejected))
        #expect(outcomes.contains(.noPasscode))
        #expect(unlocker.typed == [secret])
        #expect(store.saved().isEmpty)
    }

    @Test func theModeChangesOnlyThroughSetMode() {
        let (automation, _) = makeAutomation(.ask, unlocker: FakeUnlocker())
        #expect(automation.mode == .ask)
        automation.setMode(.untilQuit)
        #expect(automation.mode == .untilQuit)
        #expect(AutomationMode.ask.allowsAutomation == false)
        #expect(AutomationMode.always.allowsAutomation)
    }
}

@Suite struct ScreenGateTests {
    @Test func aLockedDeviceIsUnlockedBeforeTheAgentGoesOn() async throws {
        let unlocker = FakeUnlocker()
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.always, unlocker: unlocker, person: person)
        try await automation.prepare(FakeSession(device: emulator()))
        #expect(unlocker.typed == [secret])
        #expect(person.asked.isEmpty)
        // Seen unlocked just now: the next input does not read the lock state again.
        unlocker.lock()
        try await automation.prepare(FakeSession(device: emulator()))
        #expect(unlocker.typed == [secret])
    }

    @Test func askMeHandsALockedDeviceToThePerson() async throws {
        let unlocker = FakeUnlocker()
        let person = RecordingPerson(.done)
        let (automation, _) = makeAutomation(.ask, unlocker: unlocker, person: person)
        try await automation.prepare(FakeSession(device: emulator()))
        #expect(person.asked.map(\.reason) == [.deviceLocked])
        #expect(person.asked.first?.deviceID == pixel)
        #expect(unlocker.typed.isEmpty)
    }

    @Test func aDeclinedUnlockStopsTheTool() async {
        let person = RecordingPerson(.declined)
        let (automation, _) = makeAutomation(.ask, unlocker: FakeUnlocker(), person: person)
        await #expect(throws: DeviceError.self) {
            try await automation.prepare(FakeSession(device: emulator()))
        }
    }

    @Test func unlockedAndUnreadableDevicesPassStraightThrough() async throws {
        for state in [false, nil] as [Bool?] {
            let person = RecordingPerson()
            let (automation, _) = makeAutomation(.ask, unlocker: FakeUnlocker(locked: state), person: person)
            try await automation.prepare(FakeSession(device: emulator()))
            #expect(person.asked.isEmpty)
        }
    }

    @Test func simulatorsHaveNoPasscode() async throws {
        let person = RecordingPerson()
        let (automation, _) = makeAutomation(.ask, unlocker: FakeUnlocker(), person: person)
        let simulator = DeviceDescriptor(
            id: pixel, name: "iPhone", kind: .simulator, platform: .iOS, osVersion: "26", modelName: "iPhone 17",
            state: .booted, backendID: "fake")
        try await automation.prepare(FakeSession(device: simulator))
        #expect(person.asked.isEmpty)
    }

    @Test func nothingTheAgentOrThePersonSeesHoldsThePasscode() async {
        var texts: [String] = []
        // Every way a try can end, through the gate and through requests.
        let cases: [(FakeUnlocker, HandoffOutcome)] = [
            (FakeUnlocker(correct: "0000"), .declined),
            (FakeUnlocker(entryAppears: false), .declined),
            (FakeUnlocker(locked: false, showingEntry: true), .done),
            (FakeUnlocker(), .done),
        ]
        for (unlocker, answer) in cases {
            let person = RecordingPerson(answer)
            let (automation, _) = makeAutomation(.always, unlocker: unlocker, person: person)
            do {
                try await automation.prepare(FakeSession(device: emulator()))
            } catch {
                texts.append(error.localizedDescription)
                texts.append(String(describing: error))
            }
            for action in [DeviceAutomation.Action.unlock, .passcodePrompt] {
                texts.append(String(describing: await automation.perform(action, on: pixel)))
            }
            texts += person.asked.map { "\($0)" }
            texts += ((try? automation.store.saved()) ?? []).map { "\($0)" }
        }
        texts.append(PasscodeStoreError(action: "save the passcode", status: -25300).localizedDescription)
        #expect(!texts.isEmpty)
        for text in texts { #expect(!text.contains(secret), "\(text)") }
    }
}
