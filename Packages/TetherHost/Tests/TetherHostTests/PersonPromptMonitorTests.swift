import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherHost
import TetherPrompts

@MainActor
@Suite(.timeLimit(.minutes(1)))
struct PersonPromptMonitorTests {
    private final class List: PersonRequestList {
        var openRequests: [OpenPersonRequest] = []
        nonisolated func changes() -> AsyncStream<Void> { AsyncStream { _ in } }
        func raise(_ request: HandoffRequest, title: String) -> UUID {
            openRequests.append(OpenPersonRequest(request: request, title: title, isWaiting: false, isEntering: false))
            return request.id
        }
        func withdraw(_ id: UUID) { openRequests.removeAll { $0.request.id == id } }
        func answer(_ id: UUID, with outcome: HandoffOutcome) { withdraw(id) }
        func beginEntering(_ id: UUID) -> HandoffRequest? {
            guard let index = openRequests.firstIndex(where: { $0.request.id == id && !$0.isEntering }) else { return nil }
            openRequests[index].isEntering = true
            return openRequests[index].request
        }
        func endEntering(_ id: UUID) {
            for index in openRequests.indices where openRequests[index].request.id == id { openRequests[index].isEntering = false }
        }
    }

    private static func prompt(_ title: String?) -> Prompt {
        Prompt(kind: .passcode, title: title, buttons: [], layout: .keypad, frame: .zero, matchedText: true)
    }

    private static let call = AgentActivity(
        client: AgentClient(name: "Test Agent"), tool: "tap", summary: "Tap", deviceID: "PHONE", outcome: .succeeded
    )

    @Test func aPromptIsOnTheListUntilItGoes() async throws {
        let list = List()
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        let monitor = PersonPromptMonitor(requests: list) { _ in events }
        monitor.agentActivity(Self.call)
        prompts.yield(.appeared(Self.prompt("Enter iPhone Passcode for “XCTest”")))
        while list.openRequests.isEmpty { await Task.yield() }
        let entry = try #require(list.openRequests.first)
        #expect(entry.title == "Passcode needed")
        #expect(!entry.isWaiting)
        #expect(entry.request.deviceID == "PHONE")
        #expect(entry.request.message == "The device shows “Enter iPhone Passcode for ‘XCTest’”.")
        prompts.yield(.disappeared(Self.prompt("Enter iPhone Passcode for “XCTest”")))
        while !list.openRequests.isEmpty { await Task.yield() }
    }

    @Test func whileTheTestRunnerStartsOnlyItsPromptIsListed() async throws {
        let list = List()
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        // Turned off, which is about agents.
        let monitor = PersonPromptMonitor(requests: list, enabled: false) { _ in events }
        monitor.runnersStarting(on: ["PHONE"])
        #expect(monitor.watchedDevices == ["PHONE"])
        // One the person opened themselves, for example in Settings.
        prompts.yield(.appeared(Self.prompt("Enter Passcode")))
        prompts.yield(.disappeared(Self.prompt("Enter Passcode")))
        prompts.yield(.appeared(Self.prompt("Enter iPhone Passcode for “XCTest”")))
        while list.openRequests.isEmpty { await Task.yield() }
        let entry = try #require(list.openRequests.first)
        #expect(list.openRequests.count == 1 && entry.request.client == nil)
        #expect(entry.request.message.contains("Enable UI Automation"))
        #expect(DeviceAutomation.action(for: entry.request) == .passcodePrompt)
        monitor.runnersStarting(on: [])
        #expect(list.openRequests.isEmpty && monitor.watchedDevices.isEmpty)
    }

    @Test func anAgentAndTheTestRunnerShareAWatch() async {
        let list = List()
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        let monitor = PersonPromptMonitor(requests: list) { _ in events }
        monitor.runnersStarting(on: ["PHONE"])
        prompts.yield(.appeared(Self.prompt("Enter Passcode")))
        try? await Task.sleep(for: .milliseconds(50))
        #expect(list.openRequests.isEmpty)
        // Now an agent needs the device: the prompt on screen counts.
        monitor.agentActivity(Self.call)
        #expect(list.openRequests.count == 1)
        monitor.runnersStarting(on: [])
        #expect(list.openRequests.count == 1 && monitor.watchedDevices == ["PHONE"])
        // The agent's part ends, and the runner still starts.
        monitor.runnersStarting(on: ["PHONE"])
        monitor.setEnabled(false)
        #expect(list.openRequests.isEmpty && monitor.watchedDevices == ["PHONE"])
    }

    /// Whoever wants the device open has the mirror's Unlock button, which may have brought this page up.
    @Test func aLockedDevicesOwnPasscodePageIsNotListed() async {
        let list = List(), locked = Mutex<Bool?>(true), asked = Mutex(0)
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        let monitor = PersonPromptMonitor(requests: list, isLocked: { _ in
            asked.withLock { $0 += 1 }
            return locked.withLock { $0 }
        }) { _ in events }
        monitor.agentActivity(Self.call)
        prompts.yield(.appeared(Self.prompt("Enter Passcode")))
        while asked.withLock({ $0 }) < 1 { await Task.yield() }
        try? await Task.sleep(for: .milliseconds(50))
        #expect(list.openRequests.isEmpty)
        prompts.yield(.disappeared(Self.prompt("Enter Passcode")))

        // An unlocked device asks for someone, and so does one that does not say.
        for state in [false, nil] {
            locked.withLock { $0 = state }
            prompts.yield(.appeared(Self.prompt("Enter Passcode")))
            while list.openRequests.isEmpty { await Task.yield() }
            prompts.yield(.disappeared(Self.prompt("Enter Passcode")))
            while !list.openRequests.isEmpty { await Task.yield() }
        }
        // The test runner's prompt is never the lock screen.
        locked.withLock { $0 = true }
        prompts.yield(.appeared(Self.prompt("Enter iPhone Passcode for “XCTest”")))
        while list.openRequests.isEmpty { await Task.yield() }
        #expect(asked.withLock { $0 } == 3)
    }

    // MARK: Answering a prompt on the list

    private final class Sheet: DeviceUnlocker {
        let shows = Mutex(true)
        let isRight: Bool
        init(isRight: Bool) { self.isRight = isRight }
        func isLocked() async throws -> Bool? { false }
        func showPasscodeEntry() async throws {}
        func isShowingPasscodeEntry() async throws -> Bool { shows.withLock { $0 } }
        func type(_ passcode: Passcode, onFirstKey: @escaping @Sendable () -> Void) async throws {
            onFirstKey()
            if isRight { shows.withLock { $0 = false } }
        }
    }

    @Test(arguments: [true, false]) func aPromptOnTheListTakesAPasscode(isRight: Bool) async throws {
        let list = List(), sheet = Sheet(isRight: isRight)
        let prompts = PasscodePrompts(list: list) { _ in
            PasscodeEntry(unlocker: sheet, settleTimeout: .milliseconds(100), checkInterval: .milliseconds(10))
        }
        let code = try #require(Passcode("0123"))
        #expect(await !prompts.isShown("PHONE"))
        #expect(await prompts.answer(code, "PHONE") == .noEntry)
        _ = list.raise(HandoffRequest(deviceID: "PHONE", reason: .authentication, message: PersonPromptMonitor.runnerMessage), title: "Passcode needed")
        #expect(await prompts.isShown("PHONE"))
        #expect(await !prompts.isShown("OTHER"))
        #expect(await prompts.answer(code, "PHONE") == (isRight ? .accepted : .rejected))
        // A wrong one leaves it there, free for the next try.
        #expect(list.openRequests.map(\.isEntering) == (isRight ? [] : [false]))
    }

    @Test func aPromptAnAgentAskedAboutIsNotListedTwice() async {
        let list = List()
        list.openRequests = [OpenPersonRequest(
            request: HandoffRequest(deviceID: "PHONE", message: "Enter it"), title: "Your turn", isWaiting: true, isEntering: false
        )]
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        let monitor = PersonPromptMonitor(requests: list) { _ in events }
        monitor.agentActivity(Self.call)
        prompts.yield(.appeared(Self.prompt("Enter Passcode")))
        try? await Task.sleep(for: .milliseconds(50))
        #expect(list.openRequests.count == 1)
    }

    @Test func turnedOffItTakesItsRequestsAwayAndSaysSo() async {
        let list = List()
        let (events, prompts) = AsyncStream<PromptEvent>.makeStream()
        let monitor = PersonPromptMonitor(requests: list) { _ in events }
        var changes: [Bool] = []
        monitor.onChange = { changes.append($0) }
        monitor.agentActivity(Self.call)
        prompts.yield(.appeared(Self.prompt(nil)))
        while list.openRequests.isEmpty { await Task.yield() }
        #expect(list.openRequests.first?.request.message.contains("I’m Done") == false)
        monitor.setEnabled(false)
        #expect(list.openRequests.isEmpty)
        #expect(monitor.watchedDevices.isEmpty)
        #expect(changes == [false])
    }
}
