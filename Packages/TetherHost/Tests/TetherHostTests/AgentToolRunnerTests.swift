import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherRemoteHost

/// The runner Tether.app and the daemon share: the app keeps its server and, as a Fleet host,
/// accepts only simulators and emulators; the daemon holds its server weakly and lists the tools
/// that ask the person only while someone is at its terminal.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct AgentToolRunnerTests {
    /// Whether someone is at the daemon's terminal, changed while a runner holds it.
    private final class Attendance: Sendable {
        private let attended = Mutex(false)
        var isAttended: Bool {
            get { attended.withLock { $0 } }
            set { attended.withLock { $0 = newValue } }
        }
    }

    /// An agent server over fake devices, never started, with its folders in a scratch folder.
    private static func makeServer(registry: DeviceRegistry, folder: URL) -> TetherAgentServer {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return TetherAgentServer(
            registry: registry, approvals: FixedApprovalProvider(.deny), socketURL: folder.appending(path: "mcp.sock"),
            serverVersion: "test",
            options: TetherAgentServer.Options(
                screenshotsFolder: folder.appending(path: "Screenshots"), downloadsFolder: folder.appending(path: "Downloads"),
                derivedDataFolder: folder.appending(path: "Derived"), cachesFolder: folder.appending(path: "Caches")
            )
        )
    }

    private static func scratchFolder() -> URL {
        // Short, so the socket path stays within the Unix limit.
        URL(filePath: "/tmp/tether-host-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    private static func registry() async -> DeviceRegistry {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        await registry.refresh()
        return registry
    }

    private static func call(_ tool: String, on deviceID: String, _ arguments: String = "{}") -> RemoteToolCall {
        RemoteToolCall(clientID: "browser-1", clientName: "Test Browser", deviceID: deviceID, tool: tool, argumentsJSON: arguments)
    }

    @Test func theDaemonListsAskingToolsOnlyWhileSomeoneIsAtTheTerminal() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let server = Self.makeServer(registry: await Self.registry(), folder: folder)
        let attendance = Attendance()
        let daemon = AgentToolRunner(server: server, isAttended: { attendance.isAttended })
        let app = AgentToolRunner(server: server)

        let asking = await daemon.askingTools()
        #expect(!asking.isEmpty, "the core no longer has a tool that asks the person")
        let everything = Set(await app.tools().map(\.name))
        #expect(asking.isSubset(of: everything))

        let unattended = Set(await daemon.tools().map(\.name))
        #expect(unattended == everything.subtracting(asking))

        // Read on every listing, not once when the runner is made.
        attendance.isAttended = true
        #expect(Set(await daemon.tools().map(\.name)) == everything)
        attendance.isAttended = false
        #expect(Set(await daemon.tools().map(\.name)) == unattended)

        // Hidden from the list is not hidden from these: the host needs them to judge a call.
        #expect(await daemon.askingTools() == asking)
        #expect(await daemon.hostTools() == app.hostTools())
    }

    @Test func theDaemonRunnerDoesNotKeepItsServerAlive() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        var server: TetherAgentServer? = Self.makeServer(registry: registry, folder: folder)
        let runner = AgentToolRunner(server: try #require(server), isAttended: { true })
        #expect(!(await runner.tools()).isEmpty)
        try await runner.validateLogDevice("FAKE-IPHONE")

        server = nil
        #expect(await runner.tools().isEmpty)
        #expect(await runner.hostTools().isEmpty)
        #expect(await runner.askingTools().isEmpty)
        await #expect(throws: CancellationError.self) { try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE")) }
        await #expect(throws: CancellationError.self) { try await runner.validateLogDevice("FAKE-IPHONE") }
        await #expect(throws: CancellationError.self) { try await runner.runningRecording(on: "FAKE-IPHONE") }
        await #expect(throws: CancellationError.self) {
            try await runner.replay(Self.call("replay_step", on: "FAKE-IPHONE"), permitted: { true })
        }
        await #expect(throws: CancellationError.self) {
            try await runner.installUploadedApp(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                file: folder.appending(path: "Notes.app"))
        }
    }

    @Test func theAppRunnerKeepsItsServerAlive() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        var server: TetherAgentServer? = Self.makeServer(registry: await Self.registry(), folder: folder)
        let runner = AgentToolRunner(server: try #require(server))
        server = nil
        #expect(!(await runner.tools()).isEmpty)
        let output = try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE", #"{"format":"json"}"#))
        #expect(!output.isError, "\(output.text)")
    }

    @Test func theAppFollowsLogsOnlyForAFleetSimulator() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let server = Self.makeServer(registry: registry, folder: folder)

        await #expect(throws: CancellationError.self) {
            try await AgentToolRunner(server: server).validateLogDevice("FAKE-IPHONE")
        }
        let fleet = AgentToolRunner(server: server, fleetRegistry: registry)
        try await fleet.validateLogDevice("FAKE-IPHONE")
        await #expect(throws: RemoteToolRefusal.self) { try await fleet.validateLogDevice("FAKE-PHONE") }
    }

    @Test func aFleetHostRefusesARealDeviceBeforeTheCore() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let runner = AgentToolRunner(server: Self.makeServer(registry: registry, folder: folder), fleetRegistry: registry)

        let fleetRefusal = "Only a simulator or emulator on this Mac can be used through the fleet."
        let call = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(Self.call("list_apps", on: "FAKE-PHONE"))
        }
        let replay = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.replay(Self.call("replay_step", on: "FAKE-PHONE"), permitted: { true })
        }
        let install = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.installUploadedApp(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-PHONE",
                file: folder.appending(path: "Notes.app"))
        }
        #expect([call, replay, install].map { $0?.message } == Array(repeating: fleetRefusal, count: 3))
        let output = try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE", #"{"format":"json"}"#))
        #expect(!output.isError, "\(output.text)")
        // A tool on the Mac names no device, so there is no device to check.
        let created = try await runner.call(
            Self.call("create_simulator", on: "", #"{"name":"Made In A Browser","model":"iPhone 17"}"#))
        #expect(!created.isError, "\(created.text)")
    }

    @Test func fleetDevicesMustBeAnExactSimulatorOrEmulatorID() async throws {
        let registry = await Self.registry()
        try await AgentToolRunner.checkFleetDevice("FAKE-IPHONE", in: registry)
        for id in ["FAKE-PHONE", "Fake Phone", "Fake iPhone", "fake-iphone", " FAKE-IPHONE", "unknown", ""] {
            await #expect(throws: RemoteToolRefusal.self) { try await AgentToolRunner.checkFleetDevice(id, in: registry) }
        }
    }
}
