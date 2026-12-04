import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherAndroid
import TetherCore
import TetherCoreTesting

/// Automation through the MCP server on a real Android emulator with a PIN. Opt in with
/// `TETHER_AUTOMATION_LIVE_ANDROID=1`, inside `Scripts/with-emulator.sh --no-boot <avd>` (the AVD
/// must be named `TetherTest-…`):
///
///     Scripts/heavy.sh swift build -j 8 --build-tests --package-path Packages/TetherAgent
///     TETHER_AUTOMATION_LIVE_ANDROID=1 Scripts/with-emulator.sh --no-boot TetherTest-Lock \
///         swift test --skip-build --package-path Packages/TetherAgent --filter AutomationLiveTests
///
/// It boots the AVD, sets a PIN and locks the screen, then: with Always Allow and the PIN saved
/// (in memory, never the Keychain) `launch_app` unlocks it first; with Always Ask Me `tap` hands
/// the lock to the person (who declines); a wrong saved PIN is typed once, forgotten, and the
/// person is asked. The PIN is cleared at the end, whatever happened.
@Suite(
    "Automation live",
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_AUTOMATION_LIVE_ANDROID"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_CONSOLE_PORT"] != nil,
        "set TETHER_AUTOMATION_LIVE_ANDROID=1 and run inside Scripts/with-emulator.sh --no-boot"))
struct AutomationLiveTests {
    static let pin = "2468"

    @Test func aLockedEmulatorIsUnlockedOrHandedToThePerson() async throws {
        let environment = ProcessInfo.processInfo.environment
        let avd = try #require(environment["TETHER_EMULATOR_AVD"])
        try #require(avd.hasPrefix("TetherTest-"), "refusing to drive \(avd)")
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))

        let backend = AndroidBackend()
        let id = DeviceID(avd)
        try await backend.boot(id, consolePort: port)
        let registry = DeviceRegistry(backends: [backend])
        let device = try #require(await registry.refresh().first { $0.id == id })
        try #require(device.state == .booted)
        let session = try #require(try await registry.session(for: id) as? AndroidSession)
        let unlocker = AndroidUnlocker(session: session)
        func shell(_ command: String) async throws -> String {
            try await session.runShell(command, timeout: .seconds(30)).output
        }
        func lock() async throws {
            _ = try await shell("input keyevent 223")
            for _ in 0..<20 where try await unlocker.isLocked() != true { try await Task.sleep(for: .milliseconds(250)) }
            print("LIVE: locked = \(String(describing: try await unlocker.isLocked()))")
            // The gate trusts a device it saw unlocked for a moment, so a burst of taps reads the
            // lock once; locking again inside that moment would go unseen.
            try await Task.sleep(for: DeviceAutomation.unlockedCheckInterval + .milliseconds(500))
        }

        print("LIVE: set-pin → \(try await shell("locksettings set-pin \(Self.pin)").trimmingCharacters(in: .whitespacesAndNewlines))")
        do {
            try await lock()
            try #require(try await unlocker.isLocked() == true)
            try await Self.exercise(registry: registry, device: device, unlocker: unlocker, lock: lock)
        } catch {
            Issue.record(error)
        }
        // Whatever happened, the PIN does not outlive the check: unlock with it, then clear it.
        let entry = PasscodeEntry(unlocker: unlocker)
        if try await unlocker.isLocked() == true, let passcode = Passcode(Self.pin) {
            print("LIVE: cleanup unlock → \(await entry.unlock(with: passcode))")
        }
        let cleared = try await shell("locksettings clear --old \(Self.pin)")
        print("LIVE: clear → \(cleared.trimmingCharacters(in: .whitespacesAndNewlines))")
        print("LIVE: locked after cleanup = \(String(describing: try await unlocker.isLocked()))")
    }

    private static func exercise(
        registry: DeviceRegistry, device: DeviceDescriptor, unlocker: AndroidUnlocker, lock: () async throws -> Void
    ) async throws {
        let folder = try liveScratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let person = ScriptedHandoff(.declined)
        let store = InMemoryPasscodeStore()
        store.save(try #require(Passcode(pin)), for: device.id, deviceName: device.name)
        let automation = DeviceAutomation(
            mode: .always, store: store, person: person,
            unlockers: { [id = device.id] in $0 == id ? unlocker : nil }
        )
        var options = TetherAgentServer.Options()
        options.screenGate = automation
        let server = TetherAgentServer(
            registry: registry, approvals: ScriptedApprovals([.decide(.allowOnce)]), handoff: automation,
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live", options: options
        )
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        defer { client.close() }
        _ = try await client.initialize(name: "automation-live")
        let target = JSON.string(device.id.rawValue)

        // 1. Always Allow, PIN saved: the tool unlocks the device first and goes on.
        let launched = try await client.call("launch_app", ["device": target, "bundle_id": "com.android.settings"])
        print("LIVE: always allow, launch_app → isError=\(launched.isError) text=\(launched.text)")
        #expect(!launched.isError, "\(launched.text)")
        #expect(try await unlocker.isLocked() == false)
        #expect(person.requests.isEmpty)
        #expect(!launched.text.contains(pin))

        // 2. Always Ask Me: the lock goes to the person, who declines; the agent is told.
        try await lock()
        automation.setMode(.ask)
        let tapped = try await client.call("tap", ["device": target, "x": 200, "y": 400])
        print("LIVE: ask me, tap → isError=\(tapped.isError) text=\(tapped.text)")
        print("LIVE: ask me, the person saw: \(person.requests.map { "\($0.reason): \($0.message)" })")
        #expect(tapped.isError)
        #expect(person.requests.map(\.reason) == [.deviceLocked])
        #expect(try await unlocker.isLocked() == true)
        #expect(!tapped.text.contains(pin))

        // 3. A wrong saved PIN: typed once, forgotten, then the person is asked.
        automation.setMode(.untilQuit)
        store.save(try #require(Passcode("1111")), for: device.id, deviceName: device.name)
        let wrong = try await client.call("tap", ["device": target, "x": 200, "y": 400])
        print("LIVE: wrong PIN, tap → isError=\(wrong.isError) text=\(wrong.text)")
        print("LIVE: wrong PIN, saved after = \(store.saved().map(\.deviceName)), person asked \(person.requests.count) times")
        #expect(store.saved().isEmpty)
        #expect(person.requests.count == 2)
        #expect(!wrong.text.contains("1111") && !wrong.text.contains(pin))

        await server.stop()
    }
}

private func liveScratchFolder() throws -> URL {
    let folder = FileManager.default.temporaryDirectory
        .appending(path: "tether-automation-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    return folder
}
