import Foundation
import Testing
import TetherCore
@testable import Tether

/// Running a script in a web view and copying a Mac file into an app are asked every time,
/// unless the person chose "Don't ask again" for that agent (`ApprovalRequest.askedEveryTime`).
/// The defaults suites are the tests' own, and each removes its domain and its `.plist`.

/// A suite that is removed when the test ends.
private final class ScratchDefaults {
    let name = "AskedEveryTimeTests-\(UUID().uuidString)"
    let defaults: UserDefaults

    init() {
        defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
    }

    deinit {
        defaults.removePersistentDomain(forName: name)
        // The empty domain still leaves its file behind.
        try? FileManager.default.removeItem(at: URL.libraryDirectory.appending(path: "Preferences/\(name).plist"))
    }
}

private func script(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: client), tool: "evaluate_webview_js", title: "Run JavaScript in a web page?",
        askedEveryTime: true, actionKey: "evaluate_webview_js"
    )
}

/// `write_app_file` with `source`: the core gives it a key of its own.
private func copyFile(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: client), tool: "write_app_file", title: "Write a.txt in com.example.Notes?",
        askedEveryTime: true, actionKey: "write_app_file:source"
    )
}

/// `write_app_file` with `content`: remembered as before.
private func writeText(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(client: AgentClient(name: client), tool: "write_app_file", title: "Write a.txt in com.example.Notes?")
}

private func install(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(client: AgentClient(name: client), tool: "install_app", title: "Install Notes.app?")
}

private func erasing(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(client: AgentClient(name: client), tool: "uninstall_app", title: "Uninstall?", erasesData: true)
}

@MainActor
private func waitForPending(_ center: ApprovalCenter, count: Int) async {
    while center.pendingCount < count { await Task.yield() }
}

// MARK: The request

struct AskedEveryTimeRequestTests {
    @Test func theRequestCarriesTheRuleAndTheKey() {
        #expect(script().canStopAsking)
        #expect(copyFile().canStopAsking)
        #expect(!writeText().canStopAsking)
        #expect(!install().canStopAsking)
        // Erasing is asked every time too, with nothing to stop.
        #expect(erasing().askedEveryTime)
        #expect(!erasing().canStopAsking)
        #expect(writeText().actionKey == "write_app_file")
        #expect(copyFile().actionKey == "write_app_file:source")
        #expect(copyFile().actionKey != writeText().actionKey)
        #expect(ApprovalPolicy.copyMacFileKey == copyFile().actionKey)
    }
}

// MARK: The policy

@MainActor
struct AskedEveryTimePolicyTests {
    @Test func theSwitchBeingOffDoesNotAnswerThem() {
        let policy = ApprovalPolicy()
        policy.setAsksBeforeRiskyActions(false)
        #expect(policy.automaticAnswer(for: script()) == nil)
        #expect(policy.automaticAnswer(for: copyFile()) == nil)
        // The ones that are remembered are still answered.
        #expect(policy.automaticAnswer(for: install()) == .allowedWithoutAsking)
        #expect(policy.automaticAnswer(for: writeText()) == .allowedWithoutAsking)
    }

    @Test func anAllowForTheRunFromAIsNotOfferedAndCoversNothing() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        #expect(!center.policy.allowForThisRun(script()))
        #expect(!center.policy.allowForThisRun(copyFile()))
        #expect(center.policy.allowedThisRun.isEmpty)

        let waiting = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        let id = center.current!.id
        #expect(center.allowForThisRun(id) == nil)
        // Still on screen, still unanswered.
        #expect(center.pendingCount == 1)
        #expect(center.policy.automaticAnswer(for: script()) == nil)
        center.resolveCurrent(with: .deny)
        #expect(await waiting.value == .deny)
    }

    @Test func aToolNamedInAllowCoversIt() {
        let policy = ApprovalPolicy()
        policy.allowForThisRun(tools: ["evaluate_webview_js"])
        // The person chose it by name, whichever agent asks.
        #expect(policy.automaticAnswer(for: script()) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: script(client: AgentClient.unknownName)) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: copyFile()) == nil)
    }

    @Test func aNamedWriteAppFileCoversTextAndMacFilesButAllDoesNotCoverMacFiles() {
        // `--allow all`: the core lists write_app_file (text) and leaves its source out.
        let all = ApprovalPolicy()
        all.allowForThisRun(tools: ["install_app", "write_app_file"])
        #expect(all.automaticAnswer(for: writeText()) == .allowedEarlier)
        #expect(all.automaticAnswer(for: copyFile()) == nil)
        #expect(all.automaticAnswer(for: script()) == nil)

        // `--allow write_app_file`: the core names the Mac file key too.
        let named = ApprovalPolicy()
        named.allowForThisRun(tools: ["write_app_file", "write_app_file:source"])
        #expect(named.automaticAnswer(for: writeText()) == .allowedEarlier)
        #expect(named.automaticAnswer(for: copyFile()) == .allowedEarlier)
    }

    @Test func aSavedEntryCoversThatAgentAndThatActionOnly() {
        let policy = ApprovalPolicy()
        #expect(policy.canDontAskAgain(script()))
        #expect(policy.alwaysAllow(script()))
        #expect(policy.automaticAnswer(for: script()) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: script(client: "Claude Code")) == nil)
        #expect(policy.automaticAnswer(for: copyFile()) == nil)
        // The switch changes nothing for it.
        policy.setAsksBeforeRiskyActions(false)
        #expect(policy.automaticAnswer(for: script()) == .allowedEarlier)
    }

    @Test func theMacFileKeyIsSeparateFromPlainWriteAppFile() {
        let policy = ApprovalPolicy()
        #expect(policy.alwaysAllow(writeText()))
        // An always for text never covers copying a Mac file.
        #expect(policy.automaticAnswer(for: writeText()) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: copyFile()) == nil)

        #expect(policy.alwaysAllow(copyFile()))
        #expect(policy.alwaysAllowed == [
            AlwaysAllowed(client: "Codex", tool: "write_app_file"),
            AlwaysAllowed(client: "Codex", tool: "write_app_file:source"),
        ])
        #expect(policy.automaticAnswer(for: copyFile()) == .allowedEarlier)
        // And the other way: removing the text entry leaves the Mac file one.
        policy.remove(AlwaysAllowed(client: "Codex", tool: "write_app_file"))
        #expect(policy.automaticAnswer(for: writeText()) == nil)
        #expect(policy.automaticAnswer(for: copyFile()) == .allowedEarlier)
    }

    @Test func entriesSavedBeforeStillWork() throws {
        let scratch = ScratchDefaults()
        let stored = [
            AlwaysAllowed(client: "Codex", tool: "evaluate_webview_js"),
            AlwaysAllowed(client: "Codex", tool: "write_app_file"),
            AlwaysAllowed(client: "Codex", tool: "install_app"),
        ]
        scratch.defaults.set(try JSONEncoder().encode(stored), forKey: Preferences.alwaysAllowedActions)
        let policy = ApprovalPolicy(store: scratch.defaults)
        // A saved script entry answers ahead of time, as a ticked box would.
        #expect(policy.automaticAnswer(for: script()) == .allowedEarlier)
        // A saved plain write_app_file entry keeps covering content only.
        #expect(policy.automaticAnswer(for: writeText()) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: copyFile()) == nil)
        #expect(policy.automaticAnswer(for: install()) == .allowedEarlier)
        // Another agent is not covered.
        #expect(policy.automaticAnswer(for: script(client: "Claude Code")) == nil)
    }

    @Test func aChoiceIsKeptInTheStore() {
        let scratch = ScratchDefaults()
        let policy = ApprovalPolicy(store: scratch.defaults)
        policy.alwaysAllow(copyFile())
        let reopened = ApprovalPolicy(store: scratch.defaults)
        #expect(reopened.alwaysAllowed == [AlwaysAllowed(client: "Codex", tool: "write_app_file:source")])
        #expect(reopened.automaticAnswer(for: copyFile()) == .allowedEarlier)
    }

    @Test func anUnidentifiedAgentGetsNoBoxAndNothingIsSaved() throws {
        let scratch = ScratchDefaults()
        let unknown = script(client: AgentClient.unknownName)
        let policy = ApprovalPolicy(store: scratch.defaults)
        #expect(!policy.canDontAskAgain(unknown))
        #expect(!policy.canDontAskAgain(copyFile(client: "")))
        #expect(!policy.alwaysAllow(unknown))
        #expect(policy.alwaysAllowed.isEmpty)
        // Not even when the store already holds an entry under that name.
        let stored = [AlwaysAllowed(client: AgentClient.unknownName, tool: "evaluate_webview_js")]
        scratch.defaults.set(try JSONEncoder().encode(stored), forKey: Preferences.alwaysAllowedActions)
        #expect(ApprovalPolicy(store: scratch.defaults).automaticAnswer(for: unknown) == nil)
    }

    @Test func noBoxForAnActionThatErasesData() {
        let policy = ApprovalPolicy()
        #expect(!policy.canDontAskAgain(erasing()))
        #expect(!policy.alwaysAllow(erasing()))
        policy.allowForThisRun(tools: ["uninstall_app"])
        #expect(policy.automaticAnswer(for: erasing()) == nil)
    }

    @Test func theListNamesTheEntriesClearly() {
        #expect(AlwaysAllowed(client: "Codex", tool: "evaluate_webview_js").title == "Codex · Run scripts in web views")
        #expect(AlwaysAllowed(client: "Codex", tool: "write_app_file:source").title == "Codex · Copy Mac files into apps")
        #expect(AlwaysAllowed(client: "Codex", tool: "write_app_file").title == "Codex · Write files into apps")
    }

    @Test func theSafetyPaneSaysWhatIsAskedEveryTime() {
        let text = SafetySettingsSection.askedEveryTime
        #expect(text.contains("clearing app data"))
        #expect(SafetySettingsSection.turnOffMessage.contains("clearing app data"))
        #expect(text.contains("web view"))
        #expect(text.contains("copying a file from this Mac into an app"))
        #expect(text.contains("Don\u{2019}t ask again"))
        #expect(text.contains("this list"))
        #expect(SafetySettingsSection.turnOffMessage.contains("running scripts in web views"))
    }
}

// MARK: The centre

@MainActor
struct AskedEveryTimeCenterTests {
    @Test func allowOnceWithTheBoxTickedSavesTheAgentAndAction() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(copyFile()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .allowOnce, dontAskAgain: true)
        #expect(await waiting.value == .allowAlways)
        #expect(center.policy.alwaysAllowed == [AlwaysAllowed(client: "Codex", tool: "write_app_file:source")])
        // The next one never reaches the panel.
        #expect(await center.decide(copyFile()) == .allowedEarlier)
        #expect(center.pendingCount == 0)
        // Plain text writes by the same agent still ask.
        let text = Task { await center.decide(writeText()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .deny)
        #expect(await text.value == .deny)
    }

    @Test func allowOnceWithTheBoxUntickedSavesNothing() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .allowOnce, dontAskAgain: false)
        #expect(await waiting.value == .allowOnce)
        #expect(center.policy.alwaysAllowed.isEmpty)
        // Allowing once does not allow the next time.
        let again = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .deny)
        #expect(await again.value == .deny)
    }

    @Test func denyWithTheBoxTickedSavesNothing() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .deny, dontAskAgain: true)
        #expect(await waiting.value == .deny)
        #expect(center.policy.alwaysAllowed.isEmpty)
        #expect(center.policy.automaticAnswer(for: script()) == nil)
    }

    @Test func theBoxForAnUnidentifiedAgentSavesNothing() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(script(client: AgentClient.unknownName)) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .allowOnce, dontAskAgain: true)
        #expect(await waiting.value == .allowOnce)
        #expect(center.policy.alwaysAllowed.isEmpty)
    }

    @Test func aSessionAnswerIsAllowOnceForARequestAskedEveryTime() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .allowForSession)
        #expect(await waiting.value == .allowOnce)
        #expect(center.policy.allowedThisRun.isEmpty)
    }

    @Test func choosingDontAskAgainAlsoAnswersTheSameRequestsWaitingBehindIt() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let first = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        let second = Task { await center.decide(script()) }
        await waitForPending(center, count: 2)
        let other = Task { await center.decide(copyFile()) }
        await waitForPending(center, count: 3)

        center.resolveCurrent(with: .allowOnce, dontAskAgain: true)

        #expect(await first.value == .allowAlways)
        #expect(await second.value == .allowedEarlier)
        #expect(center.pendingCount == 1)
        #expect(center.current?.actionKey == "write_app_file:source")
        center.resolveCurrent(with: .deny)
        #expect(await other.value == .deny)
    }

    @Test func dontAskAgainByIDSavesLikeTheBox() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let waiting = Task { await center.decide(script()) }
        await waitForPending(center, count: 1)
        #expect(center.dontAskAgain(center.current!.id) == .allowAlways)
        #expect(await waiting.value == .allowAlways)
        #expect(center.policy.alwaysAllowed == [AlwaysAllowed(client: "Codex", tool: "evaluate_webview_js")])

        // Not for an agent that has not said who it is: nothing is answered.
        let unknown = Task { await center.decide(script(client: AgentClient.unknownName)) }
        await waitForPending(center, count: 1)
        #expect(center.dontAskAgain(center.current!.id) == nil)
        #expect(center.pendingCount == 1)
        center.resolveCurrent(with: .deny)
        #expect(await unknown.value == .deny)
    }
}

// MARK: The notification

struct AskedEveryTimeNotificationTests {
    @Test func theButtonsNeverIncludeASessionActionForARequestAskedEveryTime() {
        let plain = ApprovalNotification.of(install(), deviceName: nil)
        #expect(plain.categoryIdentifier == ApprovalNotification.category)

        let stoppable = ApprovalNotification.of(script(), deviceName: nil, offersDontAskAgain: true)
        #expect(stoppable.categoryIdentifier == ApprovalNotification.stoppableCategory)
        #expect(stoppable.offersDontAskAgain)

        // An agent that has not said who it is: Allow and Deny only.
        let unidentified = ApprovalNotification.of(script(), deviceName: nil, offersDontAskAgain: false)
        #expect(unidentified.categoryIdentifier == ApprovalNotification.erasingCategory)

        // Erasing never offers the choice, even when it is asked to.
        let erase = ApprovalNotification.of(erasing(), deviceName: nil, offersDontAskAgain: true)
        #expect(erase.categoryIdentifier == ApprovalNotification.erasingCategory)
        #expect(!erase.offersDontAskAgain)
        #expect(ApprovalNotificationAction.dontAskAgain.title == "Don\u{2019}t Ask Again")
    }
}

// MARK: Opening browser pairing: asked every time, never saved

/// `start_browser_pairing`: the core marks it asked every time and not stoppable, so nothing is
/// ever saved for it and only `tether headless --allow start_browser_pairing` skips the question.
private func pairing(client: String = "Codex") -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: client), tool: "start_browser_pairing", title: "Let a web browser control this Mac's devices?",
        askedEveryTime: true, actionKey: "start_browser_pairing", canStopAsking: false
    )
}

@MainActor
struct NeverSavedTests {
    @Test func theRequestOffersNoBoxAndNoAlways() {
        let policy = ApprovalPolicy()
        #expect(pairing().askedEveryTime)
        #expect(!pairing().canStopAsking)
        #expect(!policy.canDontAskAgain(pairing()))
        #expect(!policy.canAlwaysAllow(pairing()))
        #expect(!policy.alwaysAllow(pairing()))
        #expect(policy.alwaysAllowed.isEmpty)
        // The other requests asked every time keep their box.
        #expect(script().canStopAsking)
        #expect(policy.canDontAskAgain(script()))
    }

    @Test func onlyTheNameInAllowCoversIt() throws {
        let scratch = ScratchDefaults()
        // An entry saved somehow (by hand, or before this rule) is ignored.
        let stored = [AlwaysAllowed(client: "Codex", tool: "start_browser_pairing")]
        scratch.defaults.set(try JSONEncoder().encode(stored), forKey: Preferences.alwaysAllowedActions)
        let policy = ApprovalPolicy(store: scratch.defaults)
        #expect(policy.automaticAnswer(for: pairing()) == nil)
        policy.setAsksBeforeRiskyActions(false)
        #expect(policy.automaticAnswer(for: pairing()) == nil)
        #expect(!policy.allowForThisRun(pairing()))
        #expect(policy.automaticAnswer(for: pairing()) == nil)
        policy.allowForThisRun(tools: ["start_browser_pairing"])
        #expect(policy.automaticAnswer(for: pairing()) == .allowedEarlier)
    }

    @Test func theTickedBoxAThisRunAndDontAskAgainSaveNothing() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let first = Task { await center.decide(pairing()) }
        await waitForPending(center, count: 1)
        // A stale tick from the panel is ignored.
        center.resolveCurrent(with: .allowOnce, dontAskAgain: true)
        #expect(await first.value == .allowOnce)
        #expect(center.policy.alwaysAllowed.isEmpty)

        let second = Task { await center.decide(pairing()) }
        await waitForPending(center, count: 1)
        let id = center.requests[0].id
        #expect(center.dontAskAgain(id) == nil)
        #expect(center.allowForThisRun(id) == nil)
        #expect(center.pendingCount == 1)
        center.resolve(id, with: .deny)
        #expect(await second.value == .deny)
        #expect(center.policy.alwaysAllowed.isEmpty)
    }

    @Test func theNotificationOffersNoDontAskAgain() {
        let notification = ApprovalNotification.of(pairing(), deviceName: nil, offersDontAskAgain: true)
        #expect(!notification.offersDontAskAgain)
        #expect(notification.askedEveryTime)
    }
}
