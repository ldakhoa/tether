import AppKit
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

// MARK: - Support

/// Stands in for the Mac's notification centre for approvals: never asks this Mac anything,
/// never posts.
@MainActor
private final class FakeApprovalNotificationCenter: ApprovalNotificationCenter {
    var onApprovalResponse: ((UUID, ApprovalNotificationAction) -> Void)?
    private(set) var registered = 0
    private(set) var posted: [ApprovalNotification] = []
    private(set) var removed: [UUID] = []

    func registerApprovalActions() { registered += 1 }
    func post(_ notification: ApprovalNotification) async { posted.append(notification) }
    func remove(_ requestIDs: [UUID]) { removed += requestIDs }

    /// The person picks a button on the notification for `id`.
    func respond(_ id: UUID, _ action: ApprovalNotificationAction) {
        onApprovalResponse?(id, action)
    }
}

/// What the controller printed and asked for.
@MainActor
private final class Output {
    var events: [HeadlessEvent] = []
    var quits = 0
    var failures = 0
    var devices: [DeviceDescriptor] = []
}

/// A controller over a real approvals queue and `HandoffCenter`, with fake notifications, wired
/// as `HeadlessSession` wires it.
@MainActor
private final class Harness {
    let approvals = ApprovalCenter(policy: ApprovalPolicy())
    let handoffs = HandoffCenter()
    let approvalCenter = FakeApprovalNotificationCenter()
    let handoffCenter = FakeHandoffNotificationCenter()
    let notifier: HandoffNotifier
    let controller: HeadlessController
    let output = Output()

    init(
        options: HeadlessOptions = HeadlessOptions(), notifications: Bool = true, devices: [DeviceDescriptor] = [],
        socketPath: String = "/scratch/mcp.sock", defaultSocketPath: String = "/scratch/mcp.sock",
        startRemoteBrowser: (@MainActor (HeadlessOptions.RemoteBrowser) async throws -> BrowserAccessForRun)? = nil
    ) {
        notifier = HandoffNotifier(center: handoffCenter)
        let handoffs = handoffs
        notifier.answer = { id, outcome in handoffs.answer(id, with: outcome) }
        let output = output
        output.devices = devices
        controller = HeadlessController(
            options: options,
            dependencies: HeadlessController.Dependencies(
                approvals: approvals,
                handoffs: handoffs,
                handoffNotifier: notifications ? notifier : nil,
                approvalNotifications: notifications ? approvalCenter : nil,
                deviceName: { $0 == "A" ? "iPhone 17 Pro" : nil },
                devices: { output.devices },
                serverStatus: { "Running · 1 agent connected" },
                socketPath: socketPath,
                defaultSocketPath: defaultSocketPath,
                emit: { output.events.append($0) },
                quit: { output.quits += 1 },
                failed: { output.failures += 1 },
                startRemoteBrowser: startRemoteBrowser
            )
        )
        controller.attach()
    }

    var events: [HeadlessEvent] { output.events }
    var lines: [String] { output.events.map(\.message) }
    func lines(_ kind: HeadlessEvent.Kind) -> [String] { output.events.filter { $0.kind == kind }.map(\.message) }

    /// An agent asks; returns its wait for the answer once the request is queued.
    func ask(_ request: ApprovalRequest) async -> Task<ApprovalDecision, Never> {
        let approvals = approvals
        let count = approvals.pendingCount
        let task = Task { await approvals.decide(request) }
        await waitUntil { approvals.pendingCount > count }
        return task
    }

    /// An agent calls request_user; returns its wait once the request is listed.
    func requestUser(_ message: String = "Approve the purchase with Face ID") async -> (UUID, Task<HandoffOutcome, Never>) {
        let handoffs = handoffs
        let request = HandoffRequest(client: claude, deviceID: "A", reason: .agentRequest, message: message)
        let task = Task { await handoffs.requestUser(request) }
        await waitUntil { handoffs.item(request.id) != nil }
        return (request.id, task)
    }
}

@MainActor
private func waitUntil(_ condition: () -> Bool) async {
    for _ in 0..<1000 where !condition() {
        try? await Task.sleep(for: .milliseconds(5))
    }
}

private let claude = AgentClient(name: "Claude Code")

private func approval(_ tool: String = "open_url", _ title: String = "Open https://example.com on iPhone 17 Pro?", erases: Bool = false) -> ApprovalRequest {
    ApprovalRequest(client: claude, tool: tool, title: title, deviceID: "A", erasesData: erases)
}

private func device(_ id: DeviceID, _ name: String, _ state: DeviceState) -> DeviceDescriptor {
    DeviceDescriptor(
        id: id, name: name, kind: .simulator, platform: .iOS, osVersion: "26.0", modelName: name,
        state: state, backendID: "simulator"
    )
}

private func scratchDefaults() -> UserDefaults {
    let name = "TetherTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

// MARK: - Typed answers

struct HeadlessCommandTests {
    @Test func readsEachAnswerWithOrWithoutANumber() {
        #expect(HeadlessCommand.parse("y") == .allow(nil))
        #expect(HeadlessCommand.parse("  Y 2 ") == .allow(2))
        #expect(HeadlessCommand.parse("yes #3") == .allow(3))
        #expect(HeadlessCommand.parse("a") == .allowForRun(nil))
        #expect(HeadlessCommand.parse("always 4") == .allowForRun(4))
        #expect(HeadlessCommand.parse("n") == .deny(nil))
        #expect(HeadlessCommand.parse("no 1") == .deny(1))
        #expect(HeadlessCommand.parse("d") == .dontAskAgain(nil))
        #expect(HeadlessCommand.parse("d #2") == .dontAskAgain(2))
        #expect(HeadlessCommand.parse("done") == .done(nil))
        #expect(HeadlessCommand.parse("done 2") == .done(2))
        #expect(HeadlessCommand.parse("status") == .status)
        #expect(HeadlessCommand.parse("quit") == .quit)
        #expect(HeadlessCommand.parse("q") == .quit)
        #expect(HeadlessCommand.parse("help") == .help)
        #expect(HeadlessCommand.parse("") == .nothing)
        #expect(HeadlessCommand.parse("   ") == .nothing)
    }

    @Test func refusesWhatItCannotRead() {
        #expect(HeadlessCommand.parse("maybe") == .unknown("maybe"))
        #expect(HeadlessCommand.parse("y two") == .unknown("y two"))
        #expect(HeadlessCommand.parse("y 0") == .unknown("y 0"))
        #expect(HeadlessCommand.parse("y 1 2") == .unknown("y 1 2"))
        #expect(HeadlessCommand.parse("quit 2") == .unknown("quit 2"))
        #expect(HeadlessCommand.parse("status now") == .unknown("status now"))
    }
}

// MARK: - Routing

@MainActor
struct HeadlessRoutingTests {
    @Test func yAllowsTheOnlyOpenApprovalOnce() async {
        let harness = Harness()
        let wait = await harness.ask(approval())
        #expect(harness.lines(.approval).first?.hasPrefix("#1 Claude Code asks: Open https://example.com on iPhone 17 Pro? (open_url, iPhone 17 Pro).") == true)
        harness.controller.handle(line: "y")
        #expect(await wait.value == .allowOnce)
        #expect(harness.lines(.answer) == ["#1 allowed once (typed here)."])
        #expect(harness.controller.open.isEmpty)
    }

    @Test func nDeniesAndWithSeveralOpenTheNumberIsNeeded() async {
        let harness = Harness()
        let first = await harness.ask(approval("open_url", "First?"))
        let second = await harness.ask(approval("install_app", "Second?"))
        harness.controller.handle(line: "n")
        #expect(harness.lines(.reply).last == "2 requests are open (#1, #2); add the number: n 2.")
        #expect(harness.approvals.pendingCount == 2)
        harness.controller.handle(line: "n 2")
        #expect(await second.value == .deny)
        harness.controller.handle(line: "y #1")
        #expect(await first.value == .allowOnce)
        harness.controller.handle(line: "y 7")
        #expect(harness.lines(.reply).last == "There is no open request #7.")
    }

    @Test func aAllowsTheToolForTheRunAndAnswersItsOtherWaitingRequests() async {
        let harness = Harness()
        let first = await harness.ask(approval("open_url", "First?"))
        let second = await harness.ask(approval("open_url", "Second?"))
        let other = await harness.ask(approval("install_app", "Third?"))
        harness.controller.handle(line: "a 1")
        #expect(await first.value == .allowForSession)
        #expect(await second.value == .allowedEarlier)
        #expect(harness.approvals.policy.allowedThisRun == ["open_url"])
        #expect(harness.lines(.answer).first == "#1 allowed, and open_url for the rest of this run (typed here).")
        #expect(harness.lines(.answer).contains("#2 allowed by an earlier choice."))
        // The next call of the tool runs without asking.
        #expect(await harness.approvals.decide(approval("open_url", "Fourth?")) == .allowedEarlier)
        harness.controller.handle(line: "n")
        #expect(await other.value == .deny)
    }

    @Test func aOnAnErasingActionAllowsItOnceAndItStillAsks() async {
        let harness = Harness()
        let erasing = approval("uninstall_app", "Remove Notes?", erases: true)
        let wait = await harness.ask(erasing)
        #expect(harness.lines(.approval).first?.contains("it erases data, so it is asked every time") == true)
        harness.controller.handle(line: "a")
        #expect(await wait.value == .allowOnce)
        #expect(harness.approvals.policy.allowedThisRun.isEmpty)
        let again = await harness.ask(approval("uninstall_app", "Remove Maps?", erases: true))
        #expect(harness.approvals.pendingCount == 1)
        harness.controller.handle(line: "n")
        #expect(await again.value == .deny)
    }

    @Test func doneAndNAnswerTheRequestsForThePerson() async {
        let harness = Harness()
        let (_, first) = await harness.requestUser("Sign in with your Apple Account")
        #expect(harness.lines(.request).first == "#1 Your turn on iPhone 17 Pro. Asked by Claude Code: Sign in with your Apple Account — type done when you have finished, or n to decline.")
        harness.controller.handle(line: "y")
        #expect(harness.lines(.reply).last?.hasPrefix("Nothing is waiting for that answer.") == true)
        harness.controller.handle(line: "done")
        #expect(await first.value == .done)
        let (_, second) = await harness.requestUser()
        harness.controller.handle(line: "y 2")
        #expect(harness.lines(.reply).last == "#2 is a request for you on the device: type done 2 when you have finished, or n 2 to decline.")
        harness.controller.handle(line: "n 2")
        #expect(await second.value == .declined)
        #expect(harness.lines(.answer) == ["#1 done (typed here).", "#2 declined (typed here)."])
    }

    @Test func doneOnAnApprovalSaysWhatToType() async {
        let harness = Harness()
        let wait = await harness.ask(approval())
        harness.controller.handle(line: "done 1")
        #expect(harness.lines(.reply).last == "#1 is an approval: type y 1, a 1, d 1 or n 1.")
        harness.controller.handle(line: "y")
        #expect(await wait.value == .allowOnce)
    }

    @Test func aWithdrawnRequestLeavesTheList() async {
        let harness = Harness()
        let wait = await harness.ask(approval())
        wait.cancel()
        await waitUntil { harness.approvals.pendingCount == 0 }
        #expect(await wait.value == .deny)
        #expect(harness.lines(.answer) == ["#1 withdrawn: the agent stopped waiting."])
        #expect(harness.controller.open.isEmpty)
    }

    @Test func statusQuitHelpAndUnknownLines() async {
        let harness = Harness(devices: [device("A", "iPhone 17 Pro", .booted), device("B", "iPad Air", .shutdown)])
        _ = await harness.ask(approval())
        harness.controller.handle(line: "status")
        let status = harness.lines(.status).last ?? ""
        #expect(status.contains("MCP server: Running · 1 agent connected"))
        #expect(status.contains("Socket: /scratch/mcp.sock"))
        #expect(status.contains("Devices: 2; running: iPhone 17 Pro"))
        #expect(status.contains("Waiting for you: #1 Claude Code asks: Open https://example.com on iPhone 17 Pro?"))
        harness.controller.handle(line: "help")
        #expect(harness.lines(.reply).last == HeadlessCommand.summary)
        harness.controller.handle(line: "maybe")
        #expect(harness.lines(.reply).last?.hasPrefix("Not an answer: “maybe”.") == true)
        harness.controller.handle(line: "quit")
        #expect(harness.output.quits == 1)
        #expect(harness.output.failures == 0)
        harness.controller.handle(line: "n")
    }
}

// MARK: - Terminal and notifications

@MainActor
struct HeadlessFirstAnswerTests {
    @Test func theTerminalAnswersFirstAndTheNotificationGoesAway() async {
        let harness = Harness()
        #expect(harness.approvalCenter.registered == 1)
        let request = approval()
        let wait = await harness.ask(request)
        await waitUntil { !harness.approvalCenter.posted.isEmpty }
        #expect(harness.approvalCenter.posted.first?.title == "Claude Code asks")
        #expect(harness.approvalCenter.posted.first?.subtitle == "iPhone 17 Pro · open_url")
        harness.controller.handle(line: "n")
        #expect(await wait.value == .deny)
        #expect(harness.approvalCenter.removed.contains(request.id))
        // The person taps Allow on a notification that is already gone: nothing changes.
        harness.approvalCenter.respond(request.id, .allow)
        #expect(harness.lines(.answer) == ["#1 denied (typed here)."])
    }

    @Test func theNotificationAnswersFirstAndTheTerminalHasNothingLeft() async {
        let harness = Harness()
        let request = approval()
        let wait = await harness.ask(request)
        harness.approvalCenter.respond(request.id, .allowForRun)
        #expect(await wait.value == .allowForSession)
        #expect(harness.lines(.answer) == ["#1 allowed, and open_url for the rest of this run (from a notification)."])
        harness.controller.handle(line: "y")
        #expect(harness.lines(.reply).last == "Nothing is waiting for that answer.")
    }

    @Test func aHandoffNotificationAnswersFirstAndTheTerminalHasNothingLeft() async {
        let harness = Harness()
        let (id, wait) = await harness.requestUser()
        await waitUntil { !harness.handoffCenter.posted.isEmpty }
        harness.handoffCenter.respond(id, .done)
        #expect(await wait.value == .done)
        #expect(harness.lines(.answer) == ["#1 done (from a notification)."])
        harness.controller.handle(line: "done")
        #expect(harness.lines(.reply).last == "Nothing is waiting for that answer.")
    }

    @Test func aHandoffAnsweredInTheTerminalTakesItsNotificationAway() async {
        let harness = Harness()
        let (id, wait) = await harness.requestUser()
        await waitUntil { !harness.handoffCenter.posted.isEmpty }
        harness.controller.handle(line: "done")
        #expect(await wait.value == .done)
        #expect(harness.handoffCenter.removed.contains(id))
    }

    @Test func withoutNotificationsNothingIsPosted() async {
        let harness = Harness(notifications: false)
        #expect(harness.approvalCenter.registered == 0)
        let wait = await harness.ask(approval())
        let (_, handoff) = await harness.requestUser()
        try? await Task.sleep(for: .milliseconds(50))
        #expect(harness.approvalCenter.posted.isEmpty)
        #expect(harness.handoffCenter.posted.isEmpty)
        harness.controller.handle(line: "y 1")
        harness.controller.handle(line: "n 2")
        #expect(await wait.value == .allowOnce)
        #expect(await handoff.value == .declined)
    }
}

// MARK: - Events

@MainActor
struct HeadlessEventTests {
    @Test func startStopDevicesAndCalls() async {
        let harness = Harness(options: HeadlessOptions(allowedTools: ["open_url"]))
        harness.controller.serverChanged(.stopped)
        harness.controller.serverChanged(.running(clientCount: 0))
        harness.controller.serverChanged(.running(clientCount: 1))
        let started = harness.lines(.started)
        #expect(started.count == 1)
        #expect(started.first?.contains("MCP server on at /scratch/mcp.sock.") == true)
        #expect(started.first?.contains("Allowed without asking for this run: open_url.") == true)
        #expect(started.first?.hasSuffix("Answers: y, a, d, n, done, status, quit.") == true)

        harness.controller.devicesChanged([device("A", "iPhone 17 Pro", .shutdown), device("B", "iPad Air", .booted)])
        harness.controller.devicesChanged([device("A", "iPhone 17 Pro", .booted), device("C", "Pixel 9", .shutdown)])
        harness.controller.devicesChanged([device("A", "iPhone 17 Pro", .shutdown), device("C", "Pixel 9", .shutdown)])
        #expect(harness.lines(.device) == [
            "2 devices; running: iPad Air.",
            "iPhone 17 Pro is running.",
            "Added Pixel 9 (iOS 26.0).",
            "Removed iPad Air (iOS 26.0, running).",
            "iPhone 17 Pro shut down.",
        ])

        var call = AgentActivity(client: claude, tool: "tap", summary: "Tap “Sign In”", deviceID: "A")
        harness.controller.activity(call)
        call.outcome = .succeeded
        harness.controller.activity(call)
        call.outcome = .failed("no such element")
        harness.controller.activity(call)
        #expect(harness.lines(.call) == [
            "Claude Code on iPhone 17 Pro: Tap “Sign In” — done",
            "Claude Code on iPhone 17 Pro: Tap “Sign In” — failed: no such element",
        ])

        // Watching the screen is one line when it starts and one when it ends, however many
        // frames it takes.
        let viewer = AgentClient(name: "tether")
        var watching = AgentActivity(client: viewer, tool: "watch_frame", summary: "Watching the screen", deviceID: "A")
        harness.controller.activity(watching)
        watching.summary = "Watched the screen for 2 minutes · 1200 frames"
        watching.outcome = .succeeded
        harness.controller.activity(watching)
        #expect(harness.lines(.call).suffix(2) == [
            "tether on iPhone 17 Pro: Watching the screen — started",
            "tether on iPhone 17 Pro: Watched the screen for 2 minutes · 1200 frames — done",
        ])

        harness.controller.stopped()
        harness.controller.stopped()
        #expect(harness.lines(.stopped) == ["Tether stopped."])
    }

    @Test func remoteBrowserSaysWhereThePageIsAndPrintsNoCode() async throws {
        let page = URL(string: "http://localhost:48632/")!
        var asked: [HeadlessOptions.RemoteBrowser] = []
        let remote = HeadlessOptions.RemoteBrowser(network: true, tailscale: true, allowedHosts: ["mac.example.ts.net"])
        let harness = Harness(options: HeadlessOptions(remoteBrowser: remote)) { options in
            asked.append(options)
            return BrowserAccessForRun(
                page: page, port: 48632, networkPages: [URL(string: "https://192.0.2.4:48634/")!],
                tailnetPages: [URL(string: "https://test-mac.example-tailnet.ts.net:48634/")!, URL(string: "https://100.64.0.5:48634/")!],
                certificateFingerprint: "AB CD", allowedHosts: ["mac.example.ts.net"], isOnForThisRun: true
            )
        }
        harness.controller.serverChanged(.running(clientCount: 0))
        await waitUntil { !harness.lines(.remote).isEmpty }
        #expect(asked == [remote])
        let event = try #require(harness.events.first { $0.kind == .remote })
        #expect(event.message.hasPrefix("Remote control in a web browser is on until Tether quits: http://localhost:48632/"))
        #expect(event.message.contains("ssh -L 48632:localhost:48632 <this Mac>"))
        #expect(event.message.contains("On this network: https://192.0.2.4:48634/"))
        #expect(event.message.contains("Over Tailscale: https://test-mac.example-tailnet.ts.net:48634/"))
        #expect(event.message.contains("Over Tailscale: https://100.64.0.5:48634/"))
        #expect(event.message.contains("Certificate SHA-256: AB CD"))
        #expect(event.message.contains("Proxy host names: mac.example.ts.net"))
        #expect(event.message.contains("it asks here first, since start_browser_pairing is not in --allow"))
        #expect(!event.message.contains("#pair="))
        #expect(event.fields["page"] == .string("http://localhost:48632/"))
        #expect(event.fields["port"] == .int(48632))
        #expect(event.fields["network"] == .strings(["https://192.0.2.4:48634/"]))
        #expect(event.fields["tailnet"] == .strings(["https://test-mac.example-tailnet.ts.net:48634/", "https://100.64.0.5:48634/"]))
        #expect(harness.lines(.error).isEmpty)
        #expect(event.fields["certificate_fingerprint"] == .string("AB CD"))
        #expect(event.fields["remote_on_for_run"] == .bool(true))
        #expect(event.fields["pairing_command"] == .string("tether remote browser"))
        #expect(event.fields["pairing_asks_first"] == .bool(true))
        #expect(event.fields["code"] == nil)
        // After the start line, once.
        #expect(harness.events.firstIndex { $0.kind == .started }! < harness.events.firstIndex { $0.kind == .remote }!)
        harness.controller.serverChanged(.running(clientCount: 1))
        try? await Task.sleep(for: .milliseconds(20))
        #expect(harness.lines(.remote).count == 1)
    }

    @Test func remoteBrowserThatCannotStartIsAnErrorAndTheRunGoesOn() async {
        let options = HeadlessOptions(allowedTools: ["start_browser_pairing"], remoteBrowser: .init())
        let harness = Harness(options: options) { _ in
            throw RemoteRefusal("The browser page could not start on port 48632: Address already in use")
        }
        harness.controller.serverChanged(.running(clientCount: 0))
        await waitUntil { !harness.lines(.error).isEmpty }
        #expect(harness.lines(.error) == ["Remote control in a web browser could not start: The browser page could not start on port 48632: Address already in use"])
        #expect(harness.output.quits == 0)
        #expect(harness.output.failures == 0)
        #expect(harness.lines(.remote).isEmpty)

        // Without the option nothing is turned on.
        var called = false
        let plain = Harness { _ in
            called = true
            throw RemoteRefusal("unused")
        }
        plain.controller.serverChanged(.running(clientCount: 0))
        try? await Task.sleep(for: .milliseconds(20))
        #expect(!called)
    }

    @Test func remoteBrowserAllowedSaysThePairingCommandWithoutAsking() async throws {
        let options = HeadlessOptions(allowedTools: ["start_browser_pairing"], remoteBrowser: .init())
        let harness = Harness(options: options) { _ in
            BrowserAccessForRun(page: URL(string: "http://localhost:48632/")!, port: 48632, isOnForThisRun: false)
        }
        harness.controller.serverChanged(.running(clientCount: 0))
        await waitUntil { !harness.lines(.remote).isEmpty }
        let event = try #require(harness.events.first { $0.kind == .remote })
        #expect(event.message.hasSuffix("For a pairing code, run tether remote browser."))
        #expect(event.fields["pairing_asks_first"] == .bool(false))
        #expect(event.fields["network_problem"] == nil)
    }

    @Test func remoteBrowserOverTailscaleOnNoTailnetIsAnErrorBesideThePage() async throws {
        let options = HeadlessOptions(allowedTools: ["start_browser_pairing"], remoteBrowser: .init(tailscale: true))
        let harness = Harness(options: options) { _ in
            BrowserAccessForRun(
                page: URL(string: "http://localhost:48632/")!, port: 48632,
                tailnetProblem: RemoteModel.notOnTailnet, isOnForThisRun: true
            )
        }
        harness.controller.serverChanged(.running(clientCount: 0))
        await waitUntil { !harness.lines(.error).isEmpty }
        #expect(harness.lines(.error) == ["Over Tailscale: not available: Tailscale is not connected on this Mac"])
        let event = try #require(harness.events.first { $0.kind == .remote })
        #expect(event.fields["tailnet_problem"] == .string(RemoteModel.notOnTailnet))
        #expect(event.fields["tailnet"] == .strings([]))
        #expect(harness.output.quits == 0)
    }

    @Test func remoteBrowserOnAnotherSocketSaysTheSocketInThePairingCommand() async throws {
        let options = HeadlessOptions(allowedTools: ["start_browser_pairing"], remoteBrowser: .init())
        let harness = Harness(
            options: options, socketPath: "/scratch/tether ci/mcp.sock",
            defaultSocketPath: "/Users/someone/Library/Application Support/Tether/mcp.sock"
        ) { _ in
            BrowserAccessForRun(page: URL(string: "http://localhost:48632/")!, port: 48632, isOnForThisRun: true)
        }
        harness.controller.serverChanged(.running(clientCount: 0))
        await waitUntil { !harness.lines(.remote).isEmpty }
        let event = try #require(harness.events.first { $0.kind == .remote })
        #expect(event.message.hasSuffix("For a pairing code, run tether remote browser --socket '/scratch/tether ci/mcp.sock'."))
        #expect(event.fields["pairing_command"] == .string("tether remote browser --socket '/scratch/tether ci/mcp.sock'"))
    }

    @Test func shellWordsQuoteOnlyWhatTheShellWouldSplit() {
        #expect(HeadlessController.shellWord("/tmp/tether-ci/mcp.sock") == "/tmp/tether-ci/mcp.sock")
        #expect(HeadlessController.shellWord("/tmp/a b/mcp.sock") == "'/tmp/a b/mcp.sock'")
        #expect(HeadlessController.shellWord("/tmp/it's/mcp.sock") == "'/tmp/it'\\''s/mcp.sock'")
        #expect(HeadlessController.shellWord("") == "''")
    }

    @Test func theFirstLoadIsOneLine() {
        let harness = Harness()
        harness.controller.devicesChanged([])
        #expect(harness.lines(.device).isEmpty)
        harness.controller.devicesChanged([device("A", "iPhone 17 Pro", .booted), device("B", "iPad Air", .shutdown)])
        harness.controller.devicesChanged([device("A", "iPhone 17 Pro", .booted)])
        #expect(harness.lines(.device) == ["2 devices; running: iPhone 17 Pro.", "Removed iPad Air (iOS 26.0)."])
    }

    @Test func withoutATerminalTheStartLinePointsAtTheNotifications() {
        let harness = Harness(options: HeadlessOptions(hasTerminal: false))
        harness.controller.serverChanged(.running(clientCount: 0))
        #expect(harness.lines(.started).first?.hasSuffix("Answer approvals and requests from the Mac notifications.") == true)
    }

    @Test func aServerThatCannotStartEndsTheRun() {
        let harness = Harness()
        harness.controller.serverChanged(.failed("address in use"))
        #expect(harness.lines(.error) == ["The MCP server could not start: address in use"])
        #expect(harness.output.quits == 1)
        #expect(harness.output.failures == 1)
        // Once running, a failure is reported and the run goes on.
        let running = Harness()
        running.controller.serverChanged(.running(clientCount: 0))
        running.controller.serverChanged(.failed("lost the socket"))
        #expect(running.lines(.error) == ["The MCP server failed: lost the socket"])
        #expect(running.output.quits == 0)
    }

    @Test func textAndJSONLines() throws {
        let time = Date(timeIntervalSince1970: 1_796_378_400) // 2026-12-04T10:00:00Z
        let event = HeadlessEvent(
            kind: .approval, message: "#1 Claude Code asks: Open?",
            fields: ["number": .int(1), "tool": .string("open_url"), "erases_data": .bool(false), "running": .strings(["A"])],
            time: time
        )
        #expect(event.textLine(timeZone: TimeZone(identifier: "UTC")!) == "10:00:00  #1 Claude Code asks: Open?")
        let line = event.line(json: true)
        #expect(!line.contains("\n"))
        let object = try #require(JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any])
        #expect(object["event"] as? String == "approval")
        #expect(object["message"] as? String == "#1 Claude Code asks: Open?")
        #expect(object["time"] as? String == "2026-12-04T10:00:00Z")
        #expect(object["number"] as? Int == 1)
        #expect(object["tool"] as? String == "open_url")
        #expect(object["erases_data"] as? Bool == false)
        #expect(object["running"] as? [String] == ["A"])
    }

    @Test func approvalEventsCarryTheirFieldsInJSON() async throws {
        let harness = Harness()
        let wait = await harness.ask(approval())
        let event = try #require(harness.events.first { $0.kind == .approval })
        #expect(event.fields["number"] == .int(1))
        #expect(event.fields["agent"] == .string("Claude Code"))
        #expect(event.fields["tool"] == .string("open_url"))
        #expect(event.fields["device"] == .string("A"))
        harness.controller.handle(line: "y")
        _ = await wait.value
        let answer = try #require(harness.events.first { $0.kind == .answer })
        #expect(answer.fields["answer"] == .string("allow_once"))
        #expect(answer.fields["from"] == .string("terminal"))
    }
}

// MARK: - Launch and server

@MainActor
struct HeadlessLaunchTests {
    @Test func headlessArgumentsGiveNoWindowDockIconOrMenuBarItem() {
        let options = LaunchOptions(
            arguments: ["Tether", "--headless", "--headless-json", "--headless-allow", "open_url, install_app"],
            environment: [:]
        )
        let headless = options.headless
        #expect(headless?.hasTerminal == true)
        #expect(headless?.json == true)
        #expect(headless?.verbose == false)
        #expect(headless?.postsNotifications == true)
        #expect(headless?.allowedTools == ["open_url", "install_app"])
        #expect(options.startsHidden(serverEnabled: false))
        #expect(options.activationPolicy == .accessory)
        #expect(!MenuBarSetting(store: scratchDefaults(), shown: true, headless: true).isShown)
    }

    @Test func remoteBrowserArgumentsTurnItOnForTheRun() {
        let options = HeadlessOptions(arguments: [
            "Tether", "--headless", "--headless-remote-browser", "--headless-remote-network",
            "--headless-remote-tailscale", "--headless-remote-hosts", "mac.example.ts.net, proxy.example.com:8443",
        ])
        #expect(options?.remoteBrowser == HeadlessOptions.RemoteBrowser(
            network: true, tailscale: true, allowedHosts: ["mac.example.ts.net", "proxy.example.com:8443"]
        ))
        let plain = HeadlessOptions(arguments: ["Tether", "--headless", "--headless-remote-browser"])
        #expect(plain?.remoteBrowser == HeadlessOptions.RemoteBrowser())
        // The network and host options mean nothing without the browser option.
        let none = HeadlessOptions(arguments: ["Tether", "--headless", "--headless-remote-network", "--headless-remote-hosts", "a.example.com"])
        #expect(none?.remoteBrowser == nil)
    }

    @Test func withoutATerminalNotificationsStayOn() {
        let options = HeadlessOptions(arguments: ["Tether", "--headless", "--detached", "--headless-no-notifications"])
        #expect(options?.hasTerminal == false)
        #expect(options?.postsNotifications == true)
        let terminal = HeadlessOptions(arguments: ["Tether", "--headless", "--headless-no-notifications", "--headless-verbose"])
        #expect(terminal?.postsNotifications == false)
        #expect(terminal?.verbose == true)
        // The running build's log: the test host is the Debug app (the release's is pinned in TetherIdentityTests).
        #expect(HeadlessOptions.logURL(home: URL(filePath: "/home/x")).path(percentEncoded: false) == "/home/x/Library/Logs/Tether Debug/Headless.log")
    }

    @Test func aNormalLaunchIsNotHeadless() {
        let options = LaunchOptions(arguments: ["Tether"], environment: [:])
        #expect(options.headless == nil)
        #expect(options.activationPolicy == .regular)
        #expect(!options.startsHidden(serverEnabled: true))
        let test = LaunchOptions(arguments: ["Tether", "--headless"], environment: ["XCTestSessionIdentifier": "x"])
        #expect(test.headless == nil)
    }

    @Test func theServerStaysOnAndTheSavedSwitchIsUnchanged() async {
        let defaults = scratchDefaults()
        defaults.set(false, forKey: ServerModel.enabledKey)
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: defaults, alwaysOn: true)
        #expect(model.isEnabled)
        model.start()
        await waitUntil { model.status == .running(clientCount: 0) }
        #expect(model.status == .running(clientCount: 0))
        model.setEnabled(false)
        #expect(model.isEnabled)
        // `tether mcp off` writes the switch; a headless run does not follow it.
        defaults.set(false, forKey: ServerModel.enabledKey)
        try? await Task.sleep(for: .milliseconds(50))
        #expect(model.isEnabled)
        #expect(server.status == .running(clientCount: 0))
        #expect(defaults.object(forKey: ServerModel.enabledKey) as? Bool == false)

        let unset = scratchDefaults()
        let other = ServerModel(server: FakeAgentServer(), defaults: unset, alwaysOn: true)
        other.start()
        other.setEnabled(false)
        #expect(unset.object(forKey: ServerModel.enabledKey) == nil)
    }
}

// MARK: - Requests asked every time

private func script(agent: String = "Claude Code") -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: agent), tool: "evaluate_webview_js", title: "Run JavaScript in a web page on iPhone 17 Pro?",
        deviceID: "A", askedEveryTime: true, actionKey: "evaluate_webview_js"
    )
}

private func copyFile(agent: String = "Claude Code") -> ApprovalRequest {
    ApprovalRequest(
        client: AgentClient(name: agent), tool: "write_app_file", title: "Write a.txt in com.example.Notes on iPhone 17 Pro?",
        deviceID: "A", askedEveryTime: true, actionKey: "write_app_file:source"
    )
}

private func pairingRequest() -> ApprovalRequest {
    ApprovalRequest(
        client: claude, tool: "start_browser_pairing", title: "Let a web browser control this Mac's devices?",
        askedEveryTime: true, actionKey: "start_browser_pairing", canStopAsking: false
    )
}

@MainActor
struct HeadlessAskedEveryTimeTests {
    @Test func browserPairingTakesOnlyYAndNAndSavesNothing() async {
        let harness = Harness()
        let wait = await harness.ask(pairingRequest())
        let line = harness.lines(.approval).first ?? ""
        #expect(line.contains("y allow once · n deny (asked every time and never saved; only --allow start_browser_pairing skips the question)"))
        #expect(!line.contains(" d "))
        #expect(harness.events.first { $0.kind == .approval }?.fields["dont_ask_again_offered"] == .bool(false))
        harness.controller.handle(line: "a")
        #expect(harness.lines(.reply).last == "#1 is asked every time and never saved, so there is no a. Type y to allow it once or n to deny.")
        harness.controller.handle(line: "d")
        #expect(harness.lines(.reply).last == "#1 is never saved, so d is not offered. Type y or n.")
        #expect(harness.approvals.pendingCount == 1)
        harness.controller.handle(line: "y")
        #expect(await wait.value == .allowOnce)
        #expect(harness.approvals.policy.alwaysAllowed.isEmpty)
        // Named in --allow, it runs without asking for the run.
        let allowed = Harness(options: HeadlessOptions(allowedTools: ["start_browser_pairing"]))
        #expect(await allowed.approvals.decide(pairingRequest()) == .allowedEarlier)
    }

    @Test func theChoicesLineOffersDAndNoA() async {
        let harness = Harness()
        let wait = await harness.ask(script())
        let line = harness.lines(.approval).first ?? ""
        #expect(line.contains("y allow once"))
        #expect(line.contains("d allow once and don\u{2019}t ask again before Claude Code does this"))
        #expect(line.contains("n deny"))
        #expect(!line.contains(" a allow"))
        harness.controller.handle(line: "n")
        #expect(await wait.value == .deny)
    }

    @Test func theJSONEventSaysAskedEveryTimeAndWhetherDIsOffered() async {
        let harness = Harness()
        let wait = await harness.ask(script())
        let unknown = await harness.ask(copyFile(agent: AgentClient.unknownName))
        let events = harness.events.filter { $0.kind == .approval }
        #expect(events.count == 2)
        #expect(events[0].fields["asked_every_time"] == .bool(true))
        #expect(events[0].fields["dont_ask_again_offered"] == .bool(true))
        #expect(events[0].fields["erases_data"] == .bool(false))
        #expect(events[0].fields["action"] == .string("evaluate_webview_js"))
        #expect(events[1].fields["asked_every_time"] == .bool(true))
        #expect(events[1].fields["dont_ask_again_offered"] == .bool(false))
        #expect(events[1].fields["action"] == .string("write_app_file:source"))
        #expect(events[1].message.contains("d is not offered because"))
        harness.controller.handle(line: "n 1")
        harness.controller.handle(line: "n 2")
        _ = await (wait.value, unknown.value)
    }

    @Test func aRequestThatIsRememberedStillSaysSo() async {
        let harness = Harness()
        let wait = await harness.ask(approval("open_url"))
        let event = harness.events.first { $0.kind == .approval }
        #expect(event?.fields["asked_every_time"] == .bool(false))
        #expect(event?.fields["dont_ask_again_offered"] == .bool(false))
        #expect(event?.message.contains("a allow open_url for this run") == true)
        harness.controller.handle(line: "n")
        _ = await wait.value
    }

    @Test func dAllowsOnceAndSavesTheAgentAndAction() async {
        let harness = Harness()
        let wait = await harness.ask(script())
        harness.controller.handle(line: "d")
        #expect(await wait.value == .allowAlways)
        #expect(harness.approvals.policy.alwaysAllowed == [AlwaysAllowed(client: "Claude Code", tool: "evaluate_webview_js")])
        #expect(harness.lines(.answer).count == 1)
        #expect(harness.lines(.answer)[0].contains("Settings \u{25B8} Safety"))
        #expect(harness.events.last?.fields["answer"] == .string("dont_ask_again"))
        // The next request from that agent is answered ahead of time.
        #expect(await harness.approvals.decide(script()) == .allowedEarlier)
        #expect(harness.approvals.pendingCount == 0)
    }

    @Test func aIsRefusedForTheseAndTheRequestStaysOpen() async {
        let harness = Harness()
        let wait = await harness.ask(copyFile())
        harness.controller.handle(line: "a")
        #expect(harness.approvals.pendingCount == 1)
        #expect(harness.approvals.policy.allowedThisRun.isEmpty)
        let reply = harness.lines(.reply).last ?? ""
        #expect(reply.contains("there is no a"))
        #expect(reply.contains("d to allow it once and not be asked about it again"))
        // Typed with a number, the same.
        harness.controller.handle(line: "a 1")
        #expect(harness.approvals.pendingCount == 1)
        harness.controller.handle(line: "y")
        #expect(await wait.value == .allowOnce)
        #expect(harness.approvals.policy.alwaysAllowed.isEmpty)
    }

    @Test func dIsNotOfferedForAnAgentThatHasNotSaidWhoItIs() async {
        let harness = Harness()
        let wait = await harness.ask(script(agent: AgentClient.unknownName))
        harness.controller.handle(line: "d")
        #expect(harness.approvals.pendingCount == 1)
        #expect(harness.lines(.reply).last?.contains("has not said who it is") == true)
        harness.controller.handle(line: "a")
        #expect(harness.lines(.reply).last?.contains("there is no a") == true)
        #expect(harness.lines(.reply).last?.contains("d to allow") == false)
        harness.controller.handle(line: "y")
        #expect(await wait.value == .allowOnce)
        #expect(harness.approvals.policy.alwaysAllowed.isEmpty)
    }

    @Test func dIsRefusedForErasingAndForARememberedRequest() async {
        let harness = Harness()
        let erase = await harness.ask(approval("uninstall_app", "Remove?", erases: true))
        harness.controller.handle(line: "d")
        #expect(harness.lines(.reply).last?.contains("erases data") == true)
        harness.controller.handle(line: "n")
        #expect(await erase.value == .deny)

        let open = await harness.ask(approval("open_url"))
        harness.controller.handle(line: "d")
        #expect(harness.lines(.reply).last?.contains("d is for requests asked every time") == true)
        harness.controller.handle(line: "n")
        #expect(await open.value == .deny)
        #expect(harness.approvals.policy.alwaysAllowed.isEmpty)
    }

    @Test func theNotificationOffersAllowDontAskAgainAndDenyAndNoSessionAction() async {
        let harness = Harness()
        let wait = await harness.ask(script())
        await waitUntil { !harness.approvalCenter.posted.isEmpty }
        let posted = harness.approvalCenter.posted[0]
        #expect(posted.categoryIdentifier == ApprovalNotification.stoppableCategory)
        #expect(posted.offersDontAskAgain)
        // Allow for This Run is not on it; a stray one answers nothing.
        harness.approvalCenter.respond(posted.requestID, .allowForRun)
        #expect(harness.approvals.pendingCount == 1)
        harness.approvalCenter.respond(posted.requestID, .dontAskAgain)
        #expect(await wait.value == .allowAlways)
        #expect(harness.approvals.policy.alwaysAllowed == [AlwaysAllowed(client: "Claude Code", tool: "evaluate_webview_js")])
        #expect(harness.lines(.answer).last?.hasSuffix("(from a notification).") == true)
    }

    @Test func theNotificationForAnUnidentifiedAgentOffersNoDontAskAgain() async {
        let harness = Harness()
        let wait = await harness.ask(copyFile(agent: AgentClient.unknownName))
        await waitUntil { !harness.approvalCenter.posted.isEmpty }
        let posted = harness.approvalCenter.posted[0]
        #expect(posted.categoryIdentifier == ApprovalNotification.erasingCategory)
        #expect(!posted.offersDontAskAgain)
        harness.approvalCenter.respond(posted.requestID, .dontAskAgain)
        #expect(harness.approvals.pendingCount == 1)
        harness.approvalCenter.respond(posted.requestID, .allow)
        #expect(await wait.value == .allowOnce)
        #expect(harness.approvals.policy.alwaysAllowed.isEmpty)
    }
}
