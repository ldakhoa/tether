import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherPrompts
@testable import Tether

// MARK: - Support

/// Stands in for the Mac's notification centre: never asks this Mac anything, never posts.
@MainActor
final class FakeHandoffNotificationCenter: HandoffNotificationCenter {
    var onResponse: ((UUID, DeviceID?, HandoffNotificationAction) -> Void)?
    var current: NotificationPermission
    /// What the person answers when asked.
    let answer: NotificationPermission
    private(set) var permissionRequests = 0
    private(set) var posted: [HandoffNotification] = []
    private(set) var removed: [UUID] = []

    init(permission: NotificationPermission = .allowed, answer: NotificationPermission = .allowed) {
        current = permission
        self.answer = answer
    }

    func permission() async -> NotificationPermission { current }

    func requestPermission() async -> NotificationPermission {
        permissionRequests += 1
        current = answer
        return current
    }

    func post(_ notification: HandoffNotification) async { posted.append(notification) }
    func remove(_ requestIDs: [UUID]) { removed += requestIDs }
    func openSystemSettings() {}

    /// The person picks an action on the notification for `id`.
    func respond(_ id: UUID, device: DeviceID? = nil, _ action: HandoffNotificationAction) {
        onResponse?(id, device, action)
    }
}

/// A centre and a notifier wired as `AppModel` wires them, with the posting work kept so tests
/// can wait for it.
@MainActor
final class HandoffHarness {
    let center = HandoffCenter()
    let fake: FakeHandoffNotificationCenter
    let notifier: HandoffNotifier
    private var work: [Task<Void, Never>] = []

    init(fake: FakeHandoffNotificationCenter = FakeHandoffNotificationCenter(), active: Bool = false, shown: Set<DeviceID> = []) {
        self.fake = fake
        notifier = HandoffNotifier(center: fake)
        notifier.isAppActive = { active }
        notifier.isShown = { id in id.map { shown.contains($0) } ?? false }
        notifier.deviceName = { $0 == "A" ? "iPhone 17 Pro" : nil }
        let center = center
        notifier.answer = { id, outcome in center.answer(id, with: outcome) }
        center.onAdd = { [unowned self] item in
            if let task = notifier.requestAdded(item) { work.append(task) }
        }
        center.onRemove = { [unowned self] item, _ in notifier.requestRemoved(item) }
    }

    /// Waits for every notification being posted.
    func settle() async {
        while !work.isEmpty {
            let task = work.removeFirst()
            await task.value
        }
    }
}

@MainActor
private func waitUntil(_ condition: () -> Bool) async {
    for _ in 0..<1000 where !condition() {
        try? await Task.sleep(for: .milliseconds(5))
    }
}

private let claude = AgentClient(name: "Claude Code")

private func request(
    _ device: DeviceID?, _ message: String = "Approve the purchase with Face ID",
    reason: HandoffRequest.Reason = .agentRequest
) -> HandoffRequest {
    HandoffRequest(client: claude, deviceID: device, reason: reason, message: message)
}

// MARK: - Centre

@MainActor
struct HandoffCenterTests {
    @Test func doneAndDeclinedReachTheAgentsThatAsked() async {
        let center = HandoffCenter()
        let first = request("A", "Approve the purchase with Face ID", reason: .authentication)
        let second = request("B", "Sign in to the test account")
        let firstTask = Task { await center.requestUser(first) }
        await waitUntil { center.count == 1 }
        let secondTask = Task { await center.requestUser(second) }
        await waitUntil { center.count == 2 }

        #expect(center.items.map(\.id) == [first.id, second.id])
        #expect(center.items.map(\.title) == ["Face ID needed", "Your turn"])
        #expect(center.items.allSatisfy { $0.origin == .agent })

        center.answer(second.id, with: .declined)
        center.answer(first.id, with: .done)
        #expect(await firstTask.value == .done)
        #expect(await secondTask.value == .declined)
        #expect(center.count == 0)
    }

    @Test func aCancelledTaskDropsItsRequestAndItsNotification() async {
        let harness = HandoffHarness()
        let asked = request("A")
        let task = Task { await harness.center.requestUser(asked) }
        await waitUntil { harness.center.count == 1 }
        await harness.settle()
        #expect(harness.fake.posted.map(\.requestID) == [asked.id])

        task.cancel()
        #expect(await task.value == .cancelled)
        await waitUntil { harness.center.count == 0 }
        #expect(harness.center.count == 0)
        #expect(harness.fake.removed == [asked.id])
    }

    @Test func requestsForTwoDevicesStayApartInOrder() {
        let center = HandoffCenter()
        let onA = center.raise(request("A", "First on A"), title: "Passcode needed")
        let onB = center.raise(request("B", "On B"), title: HandoffTitle.yourTurn)
        let anywhere = center.raise(request(nil, "No device"), title: HandoffTitle.yourTurn)
        let laterOnA = center.raise(request("A", "Second on A"), title: "Face ID needed")

        #expect(center.items.map(\.id) == [onA, onB, anywhere, laterOnA])
        #expect(center.items(for: "A").map(\.id) == [onA, laterOnA])
        #expect(center.items(for: "B").map(\.id) == [onB])
        #expect(center.unassigned.map(\.id) == [anywhere])
        // The sidebar marks the oldest request of a device no window shows.
        #expect(center.badge(for: "A", isShown: false)?.id == onA)
        #expect(center.badge(for: "A", isShown: true) == nil)
        #expect(center.badge(for: "C", isShown: false) == nil)

        center.answer(onA, with: .done)
        #expect(center.badge(for: "A", isShown: false)?.id == laterOnA)
        #expect(center.hasRequest(for: "B"))
        center.withdraw(onB)
        #expect(!center.hasRequest(for: "B"))
        #expect(center.count == 2)
    }

    @Test func theMenuBarShortensLongMessagesAtAWord() {
        #expect(HandoffTitle.abbreviated("Approve the purchase") == "Approve the purchase")
        let long = "Sign in to the staging account with the one-time code that was just sent to your phone, then stop."
        #expect(HandoffTitle.abbreviated(long) == "Sign in to the staging account with the one-time code that was just sent to…")
    }

    @Test func titlesFollowTheReasonAndTheAgentsWords() {
        #expect(HandoffTitle.of(request("A", "Enter the passcode", reason: .authentication)) == "Passcode needed")
        #expect(HandoffTitle.of(request("A", "Approve with Touch ID", reason: .authentication)) == "Touch ID needed")
        #expect(HandoffTitle.of(request("A", "Approve the payment", reason: .authentication)) == "Face ID needed")
        #expect(HandoffTitle.of(request("A", "Unlock it", reason: .deviceLocked)) == "Unlock needed")
        #expect(HandoffTitle.of(request("A", "Solve the captcha")) == "Your turn")
    }
}

// MARK: - Notifications

@MainActor
struct HandoffNotificationTests {
    @Test func theNotificationCarriesTheRequestAndItsActions() {
        let item = HandoffCenter.Item(
            request: request("A", "Approve the purchase with Face ID", reason: .authentication),
            title: "Face ID needed", origin: .agent
        )
        let content = HandoffNotifier.content(for: item, deviceName: "iPhone 17 Pro")
        #expect(content.requestID == item.id)
        #expect(content.title == "Face ID needed")
        #expect(content.subtitle == "iPhone 17 Pro · Asked by Claude Code")
        #expect(content.body == "Approve the purchase with Face ID")
        #expect(content.deviceID == "A")

        let noDevice = HandoffCenter.Item(request: request(nil, "Solve the captcha"), title: "Your turn", origin: .prompt)
        let prompt = HandoffNotifier.content(for: noDevice, deviceName: nil)
        #expect(prompt.subtitle.isEmpty)
        // Nobody waits for an answer, so there is no button for one.
        #expect(prompt.categoryIdentifier.isEmpty)
        #expect(content.categoryIdentifier == HandoffNotification.category)

        #expect(HandoffNotificationAction.done.title == "I’m Done")
        #expect(HandoffNotificationAction.decline.title == "Decline")
    }

    @Test func anActionAnswersTheRequestItBelongsTo() async {
        let harness = HandoffHarness()
        let first = request("A")
        let second = request("B")
        let firstTask = Task { await harness.center.requestUser(first) }
        await waitUntil { harness.center.count == 1 }
        let secondTask = Task { await harness.center.requestUser(second) }
        await waitUntil { harness.center.count == 2 }
        await harness.settle()
        #expect(harness.fake.posted.map(\.requestID) == [first.id, second.id])
        #expect(harness.fake.posted.first?.subtitle == "iPhone 17 Pro · Asked by Claude Code")

        harness.fake.respond(second.id, .done)
        #expect(await secondTask.value == .done)
        #expect(harness.center.items.map(\.id) == [first.id])
        harness.fake.respond(first.id, .decline)
        #expect(await firstTask.value == .declined)
        #expect(harness.center.count == 0)
    }

    @Test func aClickShowsTheRequestsDevice() async {
        let harness = HandoffHarness()
        var shown: [DeviceID?] = []
        harness.notifier.show = { shown.append($0) }
        let id = harness.center.raise(request("A"), title: "Passcode needed")
        await harness.settle()
        harness.fake.respond(id, device: "A", .open)
        #expect(shown == ["A"])
        // A click does not answer.
        #expect(harness.center.count == 1)
    }

    @Test func nothingIsSentWhileThePersonLooksAtTheDevice() async {
        let looking = HandoffHarness(active: true, shown: ["A"])
        looking.center.raise(request("A"), title: "Passcode needed")
        await looking.settle()
        #expect(looking.fake.posted.isEmpty)
        // Another device, not on screen: sent.
        let elsewhere = looking.center.raise(request("B"), title: "Passcode needed")
        await looking.settle()
        #expect(looking.fake.posted.map(\.requestID) == [elsewhere])

        // The device is shown but Tether is in the background: sent.
        let away = HandoffHarness(active: false, shown: ["A"])
        away.center.raise(request("A"), title: "Passcode needed")
        await away.settle()
        #expect(away.fake.posted.count == 1)
    }

    @Test func aRequestEndingAnyWayRemovesItsNotification() async {
        let harness = HandoffHarness()
        let answered = harness.center.raise(request("A"), title: "Passcode needed")
        let withdrawn = harness.center.raise(request("B"), title: "Passcode needed")
        await harness.settle()
        harness.center.answer(answered, with: .done)
        harness.center.withdraw(withdrawn)
        #expect(harness.fake.removed == [answered, withdrawn])
    }

    @Test func permissionIsAskedOnceAndOnlyWhenNeeded() async {
        let fake = FakeHandoffNotificationCenter(permission: .notDetermined, answer: .allowed)
        let harness = HandoffHarness(fake: fake, active: true, shown: ["A"])
        // A request the person sees needs no notification, so nothing is asked.
        harness.center.raise(request("A"), title: "Passcode needed")
        await harness.settle()
        #expect(fake.permissionRequests == 0)

        // Two at once that need one: asked once, both sent.
        harness.center.raise(request("B"), title: "Passcode needed")
        harness.center.raise(request("C"), title: "Passcode needed")
        await harness.settle()
        #expect(fake.permissionRequests == 1)
        #expect(fake.posted.count == 2)
        #expect(harness.notifier.permission == .allowed)
    }

    @Test func afterARefusalNothingIsSentOrAskedAgain() async {
        let fake = FakeHandoffNotificationCenter(permission: .notDetermined, answer: .denied)
        let harness = HandoffHarness(fake: fake)
        harness.center.raise(request("A"), title: "Passcode needed")
        await harness.settle()
        harness.center.raise(request("B"), title: "Passcode needed")
        await harness.settle()
        #expect(fake.permissionRequests == 1)
        #expect(fake.posted.isEmpty)
        #expect(harness.notifier.permission == .denied)
        // The banner and the badge still have it.
        #expect(harness.center.count == 2)
    }

    @Test func turningTheAlertSettingOnAsksForPermission() async {
        let fake = FakeHandoffNotificationCenter(permission: .notDetermined)
        let notifier = HandoffNotifier(center: fake)
        let monitor = DevicePromptMonitor(center: HandoffCenter(), store: nil, enabled: false) { _ in AsyncStream { $0.finish() } }
        monitor.onEnable = { Task { await notifier.ensurePermission() } }
        #expect(fake.permissionRequests == 0)
        monitor.setEnabled(true)
        await waitUntil { fake.permissionRequests == 1 }
        #expect(fake.permissionRequests == 1)
    }
}

// MARK: - Prompt watcher

/// Prompt events a test sends by hand, per device.
@MainActor
final class ScriptedPromptSource {
    private(set) var started: [DeviceID] = []
    private(set) var ended: Set<DeviceID> = []
    private var continuations: [DeviceID: AsyncStream<PromptEvent>.Continuation] = [:]

    var source: DevicePromptMonitor.Source {
        { [self] id in
            started.append(id)
            let (stream, continuation) = AsyncStream<PromptEvent>.makeStream()
            continuation.onTermination = { _ in Task { @MainActor in self.ended.insert(id) } }
            continuations[id] = continuation
            return stream
        }
    }

    func send(_ event: PromptEvent, on id: DeviceID) {
        continuations[id]?.yield(event)
    }
}

private let passcodePrompt = Prompt(kind: .passcode, title: "Enter Passcode", buttons: [], layout: .keypad, frame: .zero, matchedText: true)
private let cameraPrompt = Prompt(
    kind: .permission, permission: .camera, title: "“Shop” Would Like to Access the Camera",
    buttons: [], layout: .pair, frame: .zero, matchedText: true
)

private func call(on device: DeviceID?, _ outcome: AgentActivity.Outcome = .succeeded, id: UUID = UUID()) -> AgentActivity {
    AgentActivity(id: id, client: claude, tool: "tap", summary: "Tap", deviceID: device, outcome: outcome)
}

@MainActor
struct DevicePromptMonitorTests {
    @Test func watchesOnlyWhileTheSettingIsOnAndAnAgentWorks() async {
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: HandoffCenter(), store: nil, enabled: false, source: script.source)
        monitor.agentActivity(call(on: "A"))
        #expect(script.started.isEmpty)
        #expect(monitor.watchedDevices.isEmpty)

        monitor.setEnabled(true)
        // Turning it on watches nothing by itself: no agent is working yet.
        #expect(script.started.isEmpty)
        monitor.agentActivity(call(on: nil))
        #expect(script.started.isEmpty)
        monitor.agentActivity(call(on: "A"))
        monitor.agentActivity(call(on: "A"))
        #expect(script.started == ["A"])
        #expect(monitor.watchedDevices == ["A"])

        monitor.setEnabled(false)
        #expect(monitor.watchedDevices.isEmpty)
        await waitUntil { script.ended.contains("A") }
        #expect(script.ended == ["A"])
    }

    @Test func aPromptThatNeedsThePersonRaisesARequestUntilItGoes() async {
        let center = HandoffCenter()
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: center, store: nil, source: script.source)
        monitor.agentActivity(call(on: "A"))

        // A permission prompt is the agent's to answer.
        script.send(.appeared(cameraPrompt), on: "A")
        script.send(.appeared(passcodePrompt), on: "A")
        await waitUntil { center.count == 1 }
        let item = center.items.first
        #expect(center.count == 1)
        #expect(item?.title == "Passcode needed")
        #expect(item?.origin == .prompt)
        #expect(item?.deviceID == "A")
        #expect(item?.request.reason == .authentication)
        #expect(item?.request.client?.name == "Claude Code")
        #expect(item?.request.message == "The device shows “Enter Passcode”.")

        script.send(.disappeared(cameraPrompt), on: "A")
        script.send(.disappeared(passcodePrompt), on: "A")
        await waitUntil { center.count == 0 }
        #expect(center.count == 0)
        #expect(monitor.watchedDevices == ["A"])
    }

    @Test func aPromptIsNotRaisedAgainWhenTheAgentAlreadyAsked() async {
        let center = HandoffCenter()
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: center, store: nil, source: script.source)
        let asked = request("A", "Enter the passcode for me", reason: .authentication)
        let agent = Task { await center.requestUser(asked) }
        await waitUntil { center.count == 1 }
        monitor.agentActivity(call(on: "A"))
        script.send(.appeared(passcodePrompt), on: "A")
        try? await Task.sleep(for: .milliseconds(50))
        #expect(center.items.map(\.id) == [asked.id])
        center.answer(asked.id, with: .done)
        #expect(await agent.value == .done)
    }

    @Test func stopsWhenTheAgentHasBeenIdle() async {
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: HandoffCenter(), store: nil, idleTimeout: .milliseconds(100), source: script.source)
        let id = UUID()
        monitor.agentActivity(call(on: "A", .running, id: id))
        // A call still running keeps the agent working however long it takes.
        try? await Task.sleep(for: .milliseconds(300))
        #expect(monitor.watchedDevices == ["A"])

        monitor.agentActivity(call(on: "A", .succeeded, id: id))
        await waitUntil { monitor.watchedDevices.isEmpty }
        #expect(monitor.watchedDevices.isEmpty)
        await waitUntil { script.ended.contains("A") }
        #expect(script.ended == ["A"])

        // The agent comes back: watched again.
        monitor.agentActivity(call(on: "A"))
        #expect(script.started == ["A", "A"])
    }

    @Test func aRaisedPromptKeepsTheDeviceWatchedPastTheIdleTime() async {
        let center = HandoffCenter()
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: center, store: nil, idleTimeout: .milliseconds(100), source: script.source)
        monitor.agentActivity(call(on: "A"))
        script.send(.appeared(passcodePrompt), on: "A")
        await waitUntil { center.count == 1 }
        // The agent waits at the prompt and goes quiet.
        try? await Task.sleep(for: .milliseconds(350))
        #expect(monitor.watchedDevices == ["A"])
        #expect(center.count == 1)

        // The person answers; the next idle check stops the watch.
        center.answer(center.items[0].id, with: .done)
        await waitUntil { monitor.watchedDevices.isEmpty }
        #expect(monitor.watchedDevices.isEmpty)
    }

    @Test func aDeviceThatGoesAwayIsNoLongerWatched() async {
        let center = HandoffCenter()
        let script = ScriptedPromptSource()
        let monitor = DevicePromptMonitor(center: center, store: nil, source: script.source)
        monitor.agentActivity(call(on: "A"))
        monitor.agentActivity(call(on: "B"))
        script.send(.appeared(passcodePrompt), on: "A")
        await waitUntil { center.count == 1 }

        monitor.devicesChanged(booted: ["B"])
        #expect(monitor.watchedDevices == ["B"])
        #expect(center.count == 0)
    }

    @Test func aDeviceThatCannotReadItsScreenIsNotTriedOnEveryCall() async {
        let script = ScriptedPromptSource()
        var opened = 0
        let monitor = DevicePromptMonitor(center: HandoffCenter(), store: nil) { _ in
            opened += 1
            return AsyncStream { $0.finish() }
        }
        monitor.agentActivity(call(on: "A"))
        await waitUntil { monitor.watchedDevices.isEmpty }
        monitor.agentActivity(call(on: "A"))
        #expect(opened == 1)
        #expect(script.started.isEmpty)
        // Booted again later: tried again.
        monitor.devicesChanged(booted: [])
        monitor.agentActivity(call(on: "A"))
        #expect(opened == 2)
    }

    @Test func theWatcherReadsTheDevicesScreen() async throws {
        let device = try #require(FakeBackend.sampleDevices().first { $0.isBooted })
        let session = FakeSession(device: device)
        let home = try await session.uiTree()
        let center = HandoffCenter()
        let monitor = DevicePromptMonitor(center: center, store: nil) { _ in
            PromptWatcher(session: session, minimumInterval: .milliseconds(10), maximumInterval: .milliseconds(20)).events()
        }
        monitor.agentActivity(call(on: device.id))
        session.setUITree(Self.passcodeScreen)
        await waitUntil { center.count == 1 }
        #expect(center.items.first?.title == "Passcode needed")
        #expect(center.items.first?.deviceID == device.id)

        session.setUITree(home)
        await waitUntil { center.count == 0 }
        #expect(center.count == 0)
        monitor.setEnabled(false)
    }

    /// A lock screen's keypad: recognised from its shape alone.
    static var passcodeScreen: UIElement {
        let labels = ["1", "2 ABC", "3 DEF", "4 GHI", "5 JKL", "6 MNO", "7 PQRS", "8 TUV", "9 WXYZ", "0"]
        let keys = labels.enumerated().map { index, label in
            let column = index == 9 ? 1 : index % 3
            let row = index == 9 ? 3 : index / 3
            return UIElement(
                role: "Button", label: label,
                frame: CGRect(x: 60 + CGFloat(column) * 100, y: 400 + CGFloat(row) * 95, width: 80, height: 80)
            )
        }
        let title = UIElement(role: "StaticText", label: "Enter Passcode", frame: CGRect(x: 120, y: 200, width: 160, height: 24))
        return UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [title] + keys)
    }
}
