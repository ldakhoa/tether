import AppKit
import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
@testable import Tether

/// Waits on the main actor until `condition` holds, for up to two seconds.
@MainActor
private func eventually(_ condition: () -> Bool) async throws {
    for _ in 0..<200 where !condition() {
        try await Task.sleep(for: .milliseconds(10))
    }
}

@MainActor
@Test func retryingAHostConflictLeavesTheOtherServerAloneAndKeepsTheSwitchOn() async throws {
    let directory = URL(filePath: "/tmp/tether-servers-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    let socket = directory.appending(path: "mcp.sock")
    func server() -> TetherAgentServer {
        TetherAgentServer(
            registry: DeviceRegistry(backends: []), approvals: FixedApprovalProvider(.deny),
            socketURL: socket, serverVersion: "test"
        )
    }
    let first = server()
    try await first.start()
    let state = socket.appendingPathExtension("state")
    let owner = try Data(contentsOf: state)
    let second = server()
    let suite = "TetherTests-\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    let model = ServerModel(server: second, address: socket, defaults: defaults)
    model.start()
    model.setEnabled(true)
    try await eventually { model.socketInUse }
    try #require(model.socketInUse)
    model.setEnabled(false)
    try await eventually { model.isHealthy && model.statusText == "Off" }
    #expect(model.isHealthy && model.statusText == "Off" && !model.socketInUse)
    model.setEnabled(true)
    try await eventually { model.socketInUse }
    try #require(model.socketInUse)
    #expect(try Data(contentsOf: state) == owner)
    #expect(first.status == .running(clientCount: 0))
    await first.stop()
    model.retryAfterConflict()
    try await eventually { model.isRunning && model.isHealthy }
    #expect(model.isRunning && model.isHealthy && !model.socketInUse)
    #expect(defaults.bool(forKey: ServerModel.enabledKey))
    await second.stop()
}

// MARK: Window tools

/// `select_device`, the mirroring tools and `remove_device_from_list`, through the app's relay
/// on the fake devices: Fake iPhone runs, Fake iPad is shut down and Fake Phone is a real device.
@MainActor
struct AgentWindowRelayTests {
    private func model(windowOpen: Bool = true) async -> (AppModel, AgentWindowRelay) {
        let relay = AgentWindowRelay(mainWindowIsOpen: { windowOpen })
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend()]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            windowControl: relay
        ))
        await model.devices.reload()
        return (model, relay)
    }

    @Test func theModelConnectsTheRelay() async {
        let (model, relay) = await model()
        #expect(relay.model === model)
        let orphan = AgentWindowRelay(mainWindowIsOpen: { true })
        await #expect(throws: AgentWindowRefusal.self) {
            try await orphan.perform(.selectDevice, on: "FAKE-IPHONE")
        }
    }

    @Test func selectingSaysWhetherTheWindowShowsIt() async throws {
        let (open, openRelay) = await model(windowOpen: true)
        let text = try await openRelay.perform(.selectDevice, on: "FAKE-IPAD")
        #expect(open.devices.selection == "FAKE-IPAD")
        #expect(text == "Selected Fake iPad in Tether's window.")

        let (closed, closedRelay) = await model(windowOpen: false)
        let closedText = try await closedRelay.perform(.selectDevice, on: "FAKE-IPAD")
        #expect(closed.devices.selection == "FAKE-IPAD")
        #expect(closedText.contains("Tether's window is closed"))
    }

    @Test func aRemovedDeviceCannotBeSelectedUntilItRuns() async throws {
        let (model, relay) = await model()
        model.devices.selection = "FAKE-IPHONE"
        _ = try await relay.perform(.removeFromList, on: "FAKE-IPAD")
        await #expect(throws: AgentWindowRefusal.self) {
            try await relay.perform(.selectDevice, on: "FAKE-IPAD")
        }
        #expect(model.devices.selection == "FAKE-IPHONE")
    }

    @Test func startStopAndReconnectDriveTheSharedMirror() async throws {
        let (model, relay) = await model()
        let start = try await relay.perform(.startMirroring, on: "FAKE-IPHONE")
        #expect(start.hasPrefix("Started mirroring Fake iPhone."))
        // Nothing shows it in a test, and the answer says so.
        #expect(start.contains("No Tether window shows Fake iPhone"))
        let mirror = try #require(model.existingMirror(for: "FAKE-IPHONE"))
        try await eventually { mirror.phase == .live }
        #expect(mirror.phase == .live)
        #expect(try await relay.perform(.startMirroring, on: "FAKE-IPHONE").hasPrefix("Fake iPhone is already mirroring"))

        let reconnect = try await relay.perform(.reconnectMirroring, on: "FAKE-IPHONE")
        #expect(reconnect.hasPrefix("Reconnecting the mirror of Fake iPhone"))
        try await eventually { mirror.phase == .live }
        #expect(mirror.phase == .live)

        let stop = try await relay.perform(.stopMirroring, on: "FAKE-IPHONE")
        #expect(stop.hasPrefix("Stopped mirroring Fake iPhone. It keeps running"))
        #expect(mirror.phase == .stopped)
        #expect(try await relay.perform(.stopMirroring, on: "FAKE-IPHONE").hasPrefix("Fake iPhone is not mirroring"))
        // Start Mirroring again, as the toolbar's button would.
        _ = try await relay.perform(.startMirroring, on: "FAKE-IPHONE")
        try await eventually { mirror.phase == .live }
        #expect(mirror.phase == .live)
    }

    @Test func aMirrorNeedsARunningDevice() async {
        let (model, relay) = await model()
        for action in [AgentWindowAction.startMirroring, .stopMirroring, .reconnectMirroring] {
            await #expect(throws: AgentWindowRefusal("Fake iPad is not running, so it has no mirror; boot_device starts it.")) {
                try await relay.perform(action, on: "FAKE-IPAD")
            }
        }
        #expect(model.existingMirror(for: "FAKE-IPAD") == nil)
    }

    @Test func removingLeavesTheDeviceKnownAndRefusesRealDevices() async throws {
        let (model, relay) = await model()
        let text = try await relay.perform(.removeFromList, on: "FAKE-IPAD")
        #expect(text.hasPrefix("Removed Fake iPad from Tether's list. It is not deleted"))
        #expect(text.contains("Settings ▸ Simulators ▸ Removed Devices"))
        #expect(model.devices.hiddenIDs == ["FAKE-IPAD"])
        #expect(model.devices.device("FAKE-IPAD") != nil)
        #expect(try await relay.perform(.removeFromList, on: "FAKE-IPAD").hasPrefix("Fake iPad is already removed"))

        // A running one stays in the list until it shuts down, and the answer says so.
        let running = try await relay.perform(.removeFromList, on: "FAKE-IPHONE")
        #expect(running.contains("the list shows it until it shuts down"))

        await #expect(throws: AgentWindowRefusal.self) {
            try await relay.perform(.removeFromList, on: "FAKE-PHONE")
        }
        #expect(!model.devices.hiddenIDs.contains("FAKE-PHONE"))
    }

    @Test func anUnknownDeviceIsRefused() async {
        let (_, relay) = await model()
        await #expect(throws: AgentWindowRefusal.self) {
            try await relay.perform(.selectDevice, on: "NOPE")
        }
    }
}

// MARK: The MCP switch from outside

@MainActor
struct ServerSwitchFromOutsideTests {
    @Test func theServerFollowsThePreferenceWhenSomethingElseWritesIt() async throws {
        let suite = "TetherTests-Switch-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: defaults)
        model.start()
        #expect(!model.isEnabled)

        // Another handle on the same store, as `tether mcp on` writes it.
        let other = try #require(UserDefaults(suiteName: suite))
        other.set(true, forKey: ServerModel.enabledKey)
        try await eventually { model.isRunning }
        #expect(model.isEnabled)
        #expect(model.isRunning)

        other.set(false, forKey: ServerModel.enabledKey)
        try await eventually { !model.isEnabled && !model.isRunning }
        #expect(!model.isEnabled)
        #expect(model.status == .stopped)

        // The app's own switch still works, and is not undone by its own write.
        model.setEnabled(true)
        try await eventually { model.isRunning }
        #expect(model.isEnabled)
        #expect(defaults.bool(forKey: ServerModel.enabledKey))
    }

    /// What `tether mcp on` does, from another process, on the test's own suite (never Tether's).
    @Test func aWriteFromAnotherProcessReachesTheServer() async throws {
        let suite = "TetherTests-Switch-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = ServerModel(server: FakeAgentServer(), defaults: defaults)
        model.start()

        let write = Process()
        write.executableURL = URL(filePath: "/usr/bin/defaults")
        write.arguments = ["write", suite, ServerModel.enabledKey, "-bool", "true"]
        try write.run()
        write.waitUntilExit()
        #expect(write.terminationStatus == 0)
        try await eventually { model.isRunning }
        #expect(model.isEnabled)
        #expect(model.isRunning)
    }
}

// MARK: Quit requests

@MainActor
struct QuitRequestListenerTests {
    @Test func aRequestForThisProcessQuitsAndOthersAreIgnored() async throws {
        // A name of the test's own, so nothing reaches any other copy of Tether.
        let name = Notification.Name("TetherTests.quitRequest.\(UUID().uuidString)")
        let pid = ProcessInfo.processInfo.processIdentifier
        var quits = 0
        let listener = QuitRequestListener(name: name, processID: pid) { quits += 1 }
        let center = DistributedNotificationCenter.default()

        center.postNotificationName(name, object: String(pid + 1), userInfo: nil, deliverImmediately: true)
        try await Task.sleep(for: .milliseconds(300))
        #expect(quits == 0)

        center.postNotificationName(name, object: String(pid), userInfo: nil, deliverImmediately: true)
        try await eventually { quits == 1 }
        #expect(quits == 1)
        withExtendedLifetime(listener) {}
    }

    /// A quit asked for from a task on the main actor (a quit request, the move to Applications
    /// at launch) holds the main queue while AppKit waits for the app's answer in a nested run
    /// loop. The answer has to arrive all the same, or the app stays open and does nothing more.
    @Test func theAnswerToQuittingArrivesWhileTheMainQueueIsHeld() {
        let answered = AnswerFlag()
        // Needs the main actor, which this test holds until it returns, so only patience ends it.
        AppDelegate.afterPreparing({ await MainActor.run {} }, patience: .milliseconds(200)) { answered.value = true }
        let deadline = Date(timeIntervalSinceNow: 5)
        while !answered.value, Date() < deadline {
            RunLoop.main.run(mode: .modalPanel, before: Date(timeIntervalSinceNow: 0.05))
        }
        #expect(answered.value)
    }

    @Test func theAnswerToQuittingFollowsThePreparation() async throws {
        let prepared = AnswerFlag()
        let answered = AnswerFlag()
        AppDelegate.afterPreparing({ await MainActor.run { prepared.value = true } }, patience: .seconds(30)) {
            #expect(prepared.value)
            answered.value = true
        }
        try await eventually { answered.value }
        #expect(answered.value)
    }

    @Test func theNameIsTheOneTheCommandPosts() {
        // The release app's, as `tether app quit` posts it (`QUIT_REQUEST` in the command).
        #expect(TetherIdentity.release.quitRequestName == "dev.tether.Tether.quitRequest")
        // The running build listens to its own: this test host is the Debug app.
        #expect(QuitRequestListener.name.rawValue == Tether.identity.quitRequestName)
        #expect(Tether.identity.bundleIdentifier == "dev.tether.Tether.debug")
        #expect(QuitRequestListener.name.rawValue == "dev.tether.Tether.debug.quitRequest")
    }
}

/// Set on the main actor by the code under test, read there by the test.
@MainActor
private final class AnswerFlag {
    var value = false
}
