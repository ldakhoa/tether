import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

private func scratchDefaults() -> UserDefaults {
    let name = "SafetyTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

private func request(
    client: String = "Codex",
    tool: String = "install_app",
    erasesData: Bool = false
) -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: client), tool: tool, title: "\(tool)?", erasesData: erasesData
    )
}

/// The erasing request an agent would make for `uninstall_app`.
private func erasing(client: String = "Codex", tool: String = "uninstall_app") -> ApprovalRequest {
    request(client: client, tool: tool, erasesData: true)
}

@MainActor
private func waitForPending(_ center: ApprovalCenter, count: Int) async {
    while center.pendingCount < count { await Task.yield() }
}

// MARK: The policy

@MainActor
struct ApprovalPolicyTests {
    @Test func startsAskingAndRemembersNothing() {
        let policy = ApprovalPolicy(store: scratchDefaults())
        #expect(policy.asksBeforeRiskyActions)
        #expect(policy.alwaysAllowed.isEmpty)
        #expect(policy.automaticAnswer(for: request()) == nil)
    }

    @Test func alwaysAllowCoversThatAgentAndThatActionOnly() {
        let policy = ApprovalPolicy()
        #expect(policy.alwaysAllow(request(client: "Codex", tool: "install_app")))
        #expect(policy.automaticAnswer(for: request(client: "Codex", tool: "install_app")) == .allowedEarlier)
        #expect(policy.automaticAnswer(for: request(client: "Codex", tool: "open_url")) == nil)
        #expect(policy.automaticAnswer(for: request(client: "Claude Code", tool: "install_app")) == nil)
    }

    @Test func aChoiceIsKeptInTheStoreAndNothingIsAddedTwice() {
        let defaults = scratchDefaults()
        let policy = ApprovalPolicy(store: defaults)
        policy.alwaysAllow(request(tool: "install_app"))
        policy.alwaysAllow(request(tool: "install_app"))
        policy.alwaysAllow(request(tool: "open_url"))
        policy.setAsksBeforeRiskyActions(false)

        let reopened = ApprovalPolicy(store: defaults)
        #expect(reopened.alwaysAllowed == [
            AlwaysAllowed(client: "Codex", tool: "install_app"),
            AlwaysAllowed(client: "Codex", tool: "open_url"),
        ])
        #expect(!reopened.asksBeforeRiskyActions)
    }

    @Test func neverForAnActionThatErasesData() {
        let policy = ApprovalPolicy(store: scratchDefaults())
        for tool in ["uninstall_app", "reset_keychain", "delete_simulator"] {
            #expect(!policy.canAlwaysAllow(erasing(tool: tool)))
            #expect(!policy.alwaysAllow(erasing(tool: tool)))
        }
        #expect(policy.alwaysAllowed.isEmpty)
        // Not even when an old or edited store holds the pair, and not with the switch off.
        policy.setAsksBeforeRiskyActions(false)
        #expect(policy.automaticAnswer(for: erasing()) == nil)
    }

    @Test func aStoredPairForAnErasingActionIsNotHonoured() throws {
        let defaults = scratchDefaults()
        let stored = [AlwaysAllowed(client: "Codex", tool: "uninstall_app")]
        defaults.set(try JSONEncoder().encode(stored), forKey: Preferences.alwaysAllowedActions)
        let policy = ApprovalPolicy(store: defaults)
        #expect(policy.automaticAnswer(for: erasing()) == nil)
    }

    @Test func neverForAnAgentThatHasNotSaidWhoItIs() {
        let policy = ApprovalPolicy()
        #expect(!policy.alwaysAllow(request(client: AgentClient.unknownName)))
        #expect(!policy.alwaysAllow(request(client: "")))
        #expect(policy.alwaysAllowed.isEmpty)
    }

    @Test func removeAndResetForgetPairs() {
        let defaults = scratchDefaults()
        let policy = ApprovalPolicy(store: defaults)
        policy.alwaysAllow(request(client: "Codex", tool: "install_app"))
        policy.alwaysAllow(request(client: "Claude Code", tool: "open_url"))
        policy.remove(AlwaysAllowed(client: "Codex", tool: "install_app"))
        #expect(policy.alwaysAllowed == [AlwaysAllowed(client: "Claude Code", tool: "open_url")])
        #expect(policy.automaticAnswer(for: request(client: "Codex", tool: "install_app")) == nil)
        #expect(ApprovalPolicy(store: defaults).alwaysAllowed.count == 1)

        policy.alwaysAllow(request(client: "Codex", tool: "install_app"))
        policy.reset()
        #expect(policy.alwaysAllowed.isEmpty)
        #expect(ApprovalPolicy(store: defaults).alwaysAllowed.isEmpty)
        #expect(policy.automaticAnswer(for: request(client: "Claude Code", tool: "open_url")) == nil)
    }

    @Test func switchedOffAnswersEverythingButTheErasingActions() {
        let policy = ApprovalPolicy()
        policy.setAsksBeforeRiskyActions(false)
        #expect(policy.automaticAnswer(for: request(tool: "install_app")) == .allowedWithoutAsking)
        #expect(policy.automaticAnswer(for: request(client: AgentClient.unknownName, tool: "open_url")) == .allowedWithoutAsking)
        #expect(policy.automaticAnswer(for: erasing()) == nil)
        policy.setAsksBeforeRiskyActions(true)
        #expect(policy.automaticAnswer(for: request()) == nil)
    }

    @Test func actionNamesReadAsTheListShowsThem() {
        #expect(AlwaysAllowed(client: "Codex", tool: "install_app").title == "Codex · Install apps")
        #expect(AlwaysAllowed(client: "Cursor", tool: "network_start").title == "Cursor · Capture network traffic")
        // A tool nobody named yet reads as its own name.
        #expect(ApprovalPolicy.actionName(for: "do_something_new") == "Do Something New")
    }
}

// MARK: The centre answers ahead of time

@MainActor
struct ApprovalCenterPolicyTests {
    @Test func anAlwaysAllowedPairIsAnsweredAtOnceWithoutThePanel() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        var shown: [String?] = []
        var queued = 0
        center.onCurrentChange = { shown.append($0?.title) }
        center.onRequestQueued = { _ in queued += 1 }
        center.policy.alwaysAllow(request())

        let decision = await center.decide(request())

        #expect(decision == .allowedEarlier)
        #expect(center.pendingCount == 0)
        #expect(shown.isEmpty)
        #expect(queued == 0)
    }

    @Test func choosingAlwaysAllowsAndRemembersThePair() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let first = Task { await center.decide(request()) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .allowAlways)
        #expect(await first.value == .allowAlways)
        #expect(center.policy.alwaysAllowed == [AlwaysAllowed(client: "Codex", tool: "install_app")])

        // The next one, same agent and action, never reaches the panel.
        #expect(await center.decide(request()) == .allowedEarlier)
        #expect(center.pendingCount == 0)
        // Another action from the same agent still asks.
        let other = Task { await center.decide(request(tool: "open_url")) }
        await waitForPending(center, count: 1)
        center.resolveCurrent(with: .deny)
        #expect(await other.value == .deny)
    }

    @Test func alwaysIsNeverHonouredForAnActionThatErasesData() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        for tool in ["uninstall_app", "reset_keychain", "delete_simulator"] {
            let task = Task { await center.decide(erasing(tool: tool)) }
            await waitForPending(center, count: 1)
            center.resolveCurrent(with: .allowAlways)
            // Allowed this once; nothing is remembered.
            #expect(await task.value == .allowOnce, "\(tool)")
        }
        #expect(center.policy.alwaysAllowed.isEmpty)
        // And it asks again.
        let again = Task { await center.decide(erasing()) }
        await waitForPending(center, count: 1)
        #expect(center.current?.tool == "uninstall_app")
        center.resolveCurrent(with: .deny)
        #expect(await again.value == .deny)
    }

    @Test func withTheSwitchOffEveryApprovalIsAllowedExceptTheErasingOnes() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        center.policy.setAsksBeforeRiskyActions(false)
        #expect(await center.decide(request(tool: "install_app")) == .allowedWithoutAsking)
        #expect(await center.decide(request(tool: "open_url")) == .allowedWithoutAsking)
        #expect(center.pendingCount == 0)

        for tool in ["uninstall_app", "reset_keychain", "delete_simulator"] {
            let task = Task { await center.decide(erasing(tool: tool)) }
            await waitForPending(center, count: 1)
            #expect(center.current?.tool == tool)
            center.resolveCurrent(with: .allowOnce)
            #expect(await task.value == .allowOnce)
        }
    }

    @Test func turningTheSwitchOffAnswersWhatIsAlreadyWaiting() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let install = Task { await center.decide(request(tool: "install_app")) }
        await waitForPending(center, count: 1)
        let uninstall = Task { await center.decide(erasing()) }
        await waitForPending(center, count: 2)

        center.policy.setAsksBeforeRiskyActions(false)

        #expect(await install.value == .allowedWithoutAsking)
        // The erasing one stays on screen.
        #expect(center.pendingCount == 1)
        #expect(center.current?.tool == "uninstall_app")
        center.resolveCurrent(with: .deny)
        #expect(await uninstall.value == .deny)
    }

    @Test func choosingAlwaysAlsoAnswersTheSameRequestsWaitingBehindIt() async {
        let center = ApprovalCenter(policy: ApprovalPolicy())
        let first = Task { await center.decide(request()) }
        await waitForPending(center, count: 1)
        let second = Task { await center.decide(request()) }
        await waitForPending(center, count: 2)
        let unrelated = Task { await center.decide(request(tool: "open_url")) }
        await waitForPending(center, count: 3)

        center.resolveCurrent(with: .allowAlways)

        #expect(await first.value == .allowAlways)
        #expect(await second.value == .allowedEarlier)
        #expect(center.pendingCount == 1)
        #expect(center.current?.tool == "open_url")
        center.resolveCurrent(with: .allowOnce)
        #expect(await unrelated.value == .allowOnce)
    }
}

// MARK: Getting the person's attention

@MainActor
final class FakeUserAttention: UserAttention {
    var isAppActive: Bool
    private(set) var bounces = 0
    private(set) var sounds = 0

    init(active: Bool) { isAppActive = active }

    func bounceDock() { bounces += 1 }
    func playSound() { sounds += 1 }
}

@MainActor
struct AttentionTests {
    @Test func bouncesAndPlaysASoundWhenTetherIsInTheBackground() {
        let fake = FakeUserAttention(active: false)
        AttentionRequester(attention: fake, defaults: scratchDefaults()).requestArrived()
        #expect(fake.bounces == 1)
        #expect(fake.sounds == 1)
    }

    @Test func doesNothingWhileTetherIsTheActiveApp() {
        let fake = FakeUserAttention(active: true)
        AttentionRequester(attention: fake, defaults: scratchDefaults()).requestArrived()
        #expect(fake.bounces == 0)
        #expect(fake.sounds == 0)
    }

    @Test func theSoundSettingTurnsOnlyTheSoundOff() {
        let defaults = scratchDefaults()
        defaults.set(false, forKey: Preferences.playSoundForRequests)
        let fake = FakeUserAttention(active: false)
        AttentionRequester(attention: fake, defaults: defaults).requestArrived()
        #expect(fake.bounces == 1)
        #expect(fake.sounds == 0)
    }

    @Test func theSoundIsOnUnlessTheyTurnedItOff() {
        #expect(Preferences.playsSoundForRequests(in: scratchDefaults()))
    }

    private func model(attention: FakeUserAttention) -> AppModel {
        AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [DemoContent.backend()]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            attention: attention
        ))
    }

    @Test func anApprovalThatWaitsForThePersonCallsThemWhenTetherIsInactive() async {
        let fake = FakeUserAttention(active: false)
        let model = model(attention: fake)
        let waiting = Task { await model.approvals.decide(request()) }
        await waitForPending(model.approvals, count: 1)
        #expect(fake.bounces == 1)
        model.approvals.resolveCurrent(with: .deny)
        _ = await waiting.value
    }

    @Test func anApprovalAnsweredAheadOfTimeDoesNotCallThem() async {
        let fake = FakeUserAttention(active: false)
        let model = model(attention: fake)
        model.approvals.policy.setAsksBeforeRiskyActions(false)
        _ = await model.approvals.decide(request())
        #expect(fake.bounces == 0)
    }

    @Test func aHandoffRequestCallsThemOnlyWhenTetherIsInactive() async {
        let inactive = FakeUserAttention(active: false)
        let first = model(attention: inactive)
        first.handoffs.raise(
            HandoffRequest(client: AgentClient(name: "Codex"), reason: .authentication, message: "Face ID"),
            title: "Face ID needed"
        )
        #expect(inactive.bounces == 1)

        let active = FakeUserAttention(active: true)
        let second = model(attention: active)
        second.handoffs.raise(
            HandoffRequest(client: AgentClient(name: "Codex"), reason: .authentication, message: "Face ID"),
            title: "Face ID needed"
        )
        #expect(active.bounces == 0)
    }

    @Test func approvalAndHandoffNeverActivateTheApp() {
        // The protocol offers a bounce and a sound and nothing that activates or orders a window.
        let fake = FakeUserAttention(active: false)
        AttentionRequester(attention: fake, defaults: scratchDefaults()).requestArrived()
        #expect(fake.isAppActive == false)
    }
}

// MARK: Disconnect all

@MainActor
struct DisconnectAllAgentsTests {
    @Test func theButtonReachesTheServer() async {
        let server = FakeAgentServer()
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [DemoContent.backend()]),
            agentServer: server,
            approvals: ApprovalCenter()
        ))
        #expect(server.disconnectAllCount == 0)
        await model.agentClients.disconnectAll()
        #expect(server.disconnectAllCount == 1)
    }

    @Test func theRowSaysHowManyAgentsAreConnected() {
        #expect(DisconnectAgentsRow.status(count: 0, isRunning: true) == "No agents are connected now.")
        #expect(DisconnectAgentsRow.status(count: 1, isRunning: true) == "1 agent is connected now.")
        #expect(DisconnectAgentsRow.status(count: 3, isRunning: true) == "3 agents are connected now.")
        #expect(DisconnectAgentsRow.status(count: 0, isRunning: false) == "The server is off.")
    }

    @Test func theServerModelCountsConnectedAgents() async {
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: scratchDefaults())
        #expect(model.connectedAgentCount == 0)
        #expect(!model.isRunning)
        server.setStatus(.running(clientCount: 2))
        model.start()
        for _ in 0..<500 where model.connectedAgentCount != 2 { try? await Task.sleep(for: .milliseconds(5)) }
        #expect(model.connectedAgentCount == 2)
        #expect(model.isRunning)
    }
}

// MARK: Settings search

struct SafetySettingsSearchTests {
    @Test func theSafetyItemsCanBeSearchedLikeTheOthers() {
        for word in ["risky", "always allowed", "disconnect", "play a sound", "erase"] {
            var navigation = SettingsNavigation()
            navigation.search(word)
            #expect(navigation.visiblePanes == [.agents], "\(word)")
        }
        #expect(SettingsPane.agents.items.contains(.askBeforeRiskyActions))
        #expect(SettingsPane.agents.items.contains(.alwaysAllowedActions))
        #expect(SettingsPane.agents.items.contains(.disconnectAgents))
        #expect(SettingsPane.agents.items.contains(.playSoundForRequests))
    }
}

// MARK: Typed text in the log

struct InputLogTests {
    @Test func typedTextAndKeysStayOutOfTheLogLine() {
        #expect(InputEvent.text("hunter2").logDescription == "text (7 characters)")
        #expect(!InputEvent.key(HIDKey(0x0B), .down).logDescription.contains("11"))
        #expect(InputEvent.key(HIDKey(0x0B), .down).logDescription.hasPrefix("key"))
        let point = CGPoint(x: 123, y: 456)
        #expect(InputEvent.touch(.began, point).logDescription == "touch (began)")
        #expect(InputEvent.touches([TouchPoint(phase: .began, location: point)]).logDescription == "touches")
        #expect(InputEvent.button(.home).logDescription.contains("home"))
    }
}
