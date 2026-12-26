import Foundation
import Testing
import TetherAgent
@testable import TetherRemoteHost
@testable import TetherDaemonCore
@testable import TetherRemoteClient

/// The `run_goal` switch on the browser page of `tether serve`: only the paired browser has it,
/// `--run-goal` sets where it starts, a change is kept for the next start, and the demo keeps it
/// off. Agents reach neither its tools nor the setting.
@Suite("run_goal on the browser page")
struct RunGoalBrowserTests {
    /// A scratch state folder, removed with the test.
    final class State {
        let folder = URL(filePath: "/tmp/td-goal-\(UUID().uuidString)")
        var settings: URL { folder.appending(path: "Settings.json") }
        deinit { try? FileManager.default.removeItem(at: folder) }
    }

    /// The tools under the switch: none, as the hub's browser of a joined Mac would have.
    struct NoTools: BrowserJevSettings.Runner {
        func tools() async -> [RemoteTool] { [] }
        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput { throw RemoteToolRefusal("none") }
        func validateLogDevice(_ deviceID: String) async throws {}
        func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String { "" }
        func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {}
    }

    /// The running server's switch.
    final class Server: @unchecked Sendable {
        private let lock = NSLock()
        private var on: Bool
        init(_ on: Bool) { self.on = on }
        var enabled: Bool {
            get { lock.withLock { on } }
            set { lock.withLock { on = newValue } }
        }
    }

    private static func call(
        _ runner: BrowserRunGoalSettings, _ tool: String, _ arguments: String = "{}", device: String = ""
    ) async throws -> [String: Any] {
        let output = try await runner.call(RemoteToolCall(
            clientID: "browser", clientName: "Test Browser", deviceID: device, tool: tool, argumentsJSON: arguments
        ))
        return try #require(JSONSerialization.jsonObject(with: Data(output.text.utf8)) as? [String: Any])
    }

    private static func settings(_ control: DaemonAppControl, server: Server, demo: Bool = false) -> BrowserRunGoalSettings {
        BrowserRunGoalSettings(
            NoTools(), refusal: demo ? BrowserRunGoalSettings.demoReason : nil,
            read: { server.enabled },
            write: { enabled in
                try control.setRunGoal(enabled)
                server.enabled = enabled
            },
            sources: {
                [
                    RunGoalSource(id: "codex", title: "Codex", program: "/opt/example/codex", model: "small", effort: nil, problem: nil),
                    RunGoalSource(id: "antigravity", title: "Antigravity", program: nil, model: "small", effort: nil, problem: "not found"),
                ]
            }
        )
    }

    @Test func theFlagOrTheLastChoiceTurnsItOnAtStartButNeverInTheDemo() throws {
        let state = State()
        let control = DaemonAppControl(file: state.settings)
        let plain = try DaemonOptions.parse([], environment: [:])
        let flag = try DaemonOptions.parse(["--run-goal"], environment: [:])
        let demo = try DaemonOptions.parse(["--run-goal", "--demo"], environment: [:])
        #expect(!control.runGoalAtStart(plain))
        #expect(control.runGoalAtStart(flag))
        #expect(!control.runGoalAtStart(demo))
        #expect(!control.runGoalAtStart(try DaemonOptions.parse(["--demo", "--run-goal"], environment: [:])))

        try control.setRunGoal(true)
        let next = DaemonAppControl(file: state.settings)
        #expect(next.runGoalAtStart(plain))
        #expect(!next.runGoalAtStart(try DaemonOptions.parse(["--demo"], environment: [:])))
        // A Mac joined to a hub has no switch to undo a kept choice with, so only the flag counts.
        let joined = ["--hub", "https://fleet.example.com"], token = ["TETHER_HUB_TOKEN": "thub_host_test"]
        #expect(!next.runGoalAtStart(try DaemonOptions.parse(joined, environment: token)))
        #expect(next.runGoalAtStart(try DaemonOptions.parse(joined + ["--run-goal"], environment: token)))
        try next.setRunGoal(false)
        #expect(!DaemonAppControl(file: state.settings).runGoalAtStart(plain))
        #expect(DaemonAppControl(file: state.settings).runGoalAtStart(flag))
        // The agents' settings list never shows it.
        let listed = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: state.settings)) as? [String: Any])
        #expect(listed["run_goal"] as? Bool == false)
    }

    @Test func aPairedBrowserTurnsItOnAndOffAndTheChoiceIsKept() async throws {
        let state = State()
        let control = DaemonAppControl(file: state.settings)
        let server = Server(false)
        let runner = Self.settings(control, server: server)
        #expect(await runner.tools().map(\.name) == [BrowserRunGoalSettings.get, BrowserRunGoalSettings.set])
        #expect(await runner.hostTools() == [BrowserRunGoalSettings.get, BrowserRunGoalSettings.set])

        let read = try await Self.call(runner, BrowserRunGoalSettings.get)
        #expect(read["enabled"] as? Bool == false)
        #expect(read["changeable"] as? Bool == true)
        #expect(read["title"] as? String == RunGoalSetting.title)
        #expect((read["description"] as? String)?.contains("goes to that program's vendor") == true)
        let sources = try #require(read["sources"] as? [[String: Any]])
        #expect(sources.map { $0["key"] as? String } == ["codex", "antigravity"])
        #expect(sources.map { $0["ready"] as? Bool } == [true, false])
        #expect(sources[1]["problem"] as? String == "not found")

        let on = try await Self.call(runner, BrowserRunGoalSettings.set, #"{"enabled":true,"expected":false}"#)
        #expect(on["enabled"] as? Bool == true)
        #expect(server.enabled)
        #expect(DaemonAppControl(file: state.settings).runGoalAtStart(try DaemonOptions.parse([], environment: [:])))

        // A tab that still shows the old value changes nothing.
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await Self.call(runner, BrowserRunGoalSettings.set, #"{"enabled":false,"expected":false}"#)
        }
        #expect(server.enabled)
        for (arguments, device) in [
            (#"{"enabled":false}"#, ""), (#"{"enabled":"false","expected":true}"#, ""),
            (#"{"enabled":false,"expected":true,"more":1}"#, ""), (#"{"enabled":false,"expected":true}"#, "FAKE-IPHONE"),
        ] {
            await #expect(throws: RemoteToolRefusal.self, "\(arguments) \(device)") {
                _ = try await Self.call(runner, BrowserRunGoalSettings.set, arguments, device: device)
            }
        }
        #expect(server.enabled)

        let off = try await Self.call(runner, BrowserRunGoalSettings.set, #"{"enabled":false,"expected":true}"#)
        #expect(off["enabled"] as? Bool == false)
        #expect(!server.enabled)
        #expect(!DaemonAppControl(file: state.settings).runGoalAtStart(try DaemonOptions.parse([], environment: [:])))
    }

    @Test func aFailedWriteLeavesTheServerAsItWas() async throws {
        let state = State()
        // A folder where the file should be cannot be replaced by a file.
        try FileManager.default.createDirectory(at: state.settings, withIntermediateDirectories: true)
        let server = Server(false)
        let runner = Self.settings(DaemonAppControl(file: state.settings), server: server)
        await #expect(throws: (any Error).self) {
            _ = try await Self.call(runner, BrowserRunGoalSettings.set, #"{"enabled":true,"expected":false}"#)
        }
        #expect(!server.enabled)
    }

    @Test func theDemoShowsItOffWithAReasonAndRefusesToTurnItOn() async throws {
        let state = State()
        let server = Server(false)
        let runner = Self.settings(DaemonAppControl(file: state.settings), server: server, demo: true)
        let read = try await Self.call(runner, BrowserRunGoalSettings.get)
        #expect(read["enabled"] as? Bool == false)
        #expect(read["changeable"] as? Bool == false)
        #expect(read["reason"] as? String == BrowserRunGoalSettings.demoReason)
        #expect((read["sources"] as? [Any])?.isEmpty == true)
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await Self.call(runner, BrowserRunGoalSettings.set, #"{"enabled":true,"expected":false}"#)
        }
        #expect(!server.enabled)
        #expect(!FileManager.default.fileExists(atPath: state.settings.path))
    }

    /// Over the real daemon with `--demo`: the paired browser sees the switch off with its reason
    /// and cannot turn it on; an agent has neither tool and cannot change the setting; a browser
    /// with a wrong code never gets as far as a tool.
    @Test func aDemoDaemonGivesOnlyThePairedBrowserTheSwitchAndKeepsItOff() async throws {
        let state = State()
        let daemon = try TestDaemon(arguments: [
            "--web-api-only", "--web-port", "0", "--pair", "--run-goal", "--state-dir", state.folder.path,
        ])
        let browser = try await pairedBrowser(daemon)
        let tools = try await browser.tools().map(\.name)
        #expect(tools.contains(BrowserRunGoalSettings.get))
        #expect(tools.contains(BrowserRunGoalSettings.set))
        let read = try await browser.callTool(BrowserRunGoalSettings.get, on: "")
        let status = try #require(JSONSerialization.jsonObject(with: Data(read.text.utf8)) as? [String: Any])
        #expect(status["enabled"] as? Bool == false)
        #expect(status["changeable"] as? Bool == false)
        #expect(status["reason"] as? String == BrowserRunGoalSettings.demoReason)
        do {
            let reply = try await browser.callTool(
                BrowserRunGoalSettings.set, on: "", argumentsJSON: #"{"enabled":true,"expected":false}"#)
            Issue.record("The demo turned run_goal on: \(reply.text)")
        } catch RemoteSessionError.failed(let error) {
            #expect(error.message == BrowserRunGoalSettings.demoReason)
        }
        browser.close()

        await #expect(throws: (any Error).self) { _ = try await pairedBrowser(daemon, token: "000000") }

        let agent = try TestMCP(socket: daemon.socket)
        _ = try agent.initialize()
        let listed = try #require(try agent.request("tools/list")["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String }
        #expect(!listed.contains(BrowserRunGoalSettings.get))
        #expect(!listed.contains(BrowserRunGoalSettings.set))
        for (tool, arguments) in [
            (BrowserRunGoalSettings.get, [String: Any]()),
            (BrowserRunGoalSettings.set, ["enabled": true, "expected": false]),
            ("set_tether_setting", ["key": "run_goal", "value": true]),
        ] {
            let reply: [String: Any]
            do { reply = try agent.call(tool, arguments: arguments, answer: "yes") } catch { continue }
            #expect(reply["isError"] as? Bool == true, "\(tool): \(reply)")
        }
        try await daemon.stop()
        #expect(!FileManager.default.fileExists(atPath: state.settings.path))
    }

    /// Over a real daemon serving no devices (an empty simulator set of its own, no real devices):
    /// `--run-goal` starts it on, the paired browser turns it off and on, and the next start without
    /// the flag keeps the browser's last choice.
    @Test func theBrowsersChoiceOutlivesARestart() async throws {
        let state = State()
        let devices = state.folder.appending(path: "Devices")
        try FileManager.default.createDirectory(at: devices, withIntermediateDirectories: true)
        func start(_ extra: [String]) throws -> TestDaemon {
            try TestDaemon(arguments: [
                "--web-api-only", "--web-port", "0", "--pair", "--no-real-devices",
                "--device-set", devices.path, "--state-dir", state.folder.path,
            ] + extra, demo: false)
        }
        func enabled(_ browser: RemoteSession) async throws -> Bool {
            let read = try await browser.callTool(BrowserRunGoalSettings.get, on: "")
            let status = try #require(JSONSerialization.jsonObject(with: Data(read.text.utf8)) as? [String: Any])
            #expect(status["changeable"] as? Bool == true)
            return try #require(status["enabled"] as? Bool)
        }

        let first = try start(["--run-goal"])
        var browser = try await pairedBrowser(first)
        #expect(try await enabled(browser))
        let off = try await browser.callTool(
            BrowserRunGoalSettings.set, on: "", argumentsJSON: #"{"enabled":false,"expected":true}"#)
        #expect(!off.isError, "\(off.text)")
        #expect(try await !enabled(browser))
        browser.close()
        try await first.stop()

        let second = try start([])
        browser = try await pairedBrowser(second)
        #expect(try await !enabled(browser))
        let on = try await browser.callTool(
            BrowserRunGoalSettings.set, on: "", argumentsJSON: #"{"enabled":true,"expected":false}"#)
        #expect(!on.isError, "\(on.text)")
        browser.close()
        try await second.stop()

        let third = try start([])
        browser = try await pairedBrowser(third)
        #expect(try await enabled(browser))
        browser.close()
        try await third.stop()
    }

    /// A runner that can tell which recording runs and records calls for network cleanup checks.
    final class Lookups: BrowserJevSettings.Runner, RemoteRecordingLookup, @unchecked Sendable {
        private let lock = NSLock()
        private let recordings: [String: URL]
        private var seenCalls: [RemoteToolCall] = []

        init(recordings: [String: URL]) {
            self.recordings = recordings
        }

        var calls: [RemoteToolCall] { lock.withLock { seenCalls } }

        func tools() async -> [RemoteTool] { [] }
        func validateLogDevice(_ deviceID: String) async throws {}
        func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String { "" }
        func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {}

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            lock.withLock { seenCalls.append(call) }
            switch call.tool {
            case "network_start":
                return RemoteToolOutput(text: "Started.", captureID: 7)
            case "network_status":
                return RemoteToolOutput(text: #"{"capturing":true}"#, captureID: 7)
            case "network_stop":
                return RemoteToolOutput(text: "Stopped.")
            default:
                throw RemoteToolRefusal("none")
            }
        }

        func runningRecording(on deviceID: String) async throws -> URL? {
            recordings[deviceID]
        }
    }

    /// A session's cleanup stops only its own recording and network capture: the switch forwards
    /// recording identity (returning nil when none runs), refuses cleanly when the wrapped runner
    /// lacks lookup, and passes direct capture IDs and targeted cleanup requests straight through.
    @Test func theSwitchPassesOnRecordingIdentityAndTargetedNetworkCleanup() async throws {
        let movie = URL(filePath: "/Users/someone/movie.mov")
        let lookups = Lookups(recordings: ["device": movie])
        let settings = BrowserRunGoalSettings(lookups, refusal: nil, read: { false }, write: { _ in }, sources: { [] })

        // Direct capture IDs in outputs and targeted cleanup flags in calls pass through unchanged.
        var start = RemoteToolCall(
            clientID: "browser", clientName: "Test Browser", deviceID: "device", tool: "network_start",
            argumentsJSON: "{}", allowsNetworkCapture: true
        )
        #expect(try await settings.call(start).captureID == 7)
        start.tool = "network_status"
        start.argumentsJSON = #"{"format":"json"}"#
        #expect(try await settings.call(start).captureID == 7)

        var stopCapture = RemoteToolCall(
            clientID: "browser", clientName: "Test Browser", deviceID: "device", tool: "network_stop",
            argumentsJSON: "{}", allowsNetworkCapture: true
        )
        stopCapture.networkCleanup = .capture(7)
        _ = try await settings.call(stopCapture)

        var stopRoute = stopCapture
        stopRoute.networkCleanup = .routeReset
        _ = try await settings.call(stopRoute)

        #expect(lookups.calls.map(\.tool) == ["network_start", "network_status", "network_stop", "network_stop"])
        #expect(lookups.calls.map(\.networkCleanup) == [nil, nil, .capture(7), .routeReset])
        #expect(lookups.calls.map(\.allowsNetworkCapture) == [true, true, true, true])

        // Match RemoteControlServer's runtime cast so this test compiles even without forwarding.
        let lookup = try #require((settings as any RemoteToolRunner) as? any RemoteRecordingLookup)
        #expect(try await lookup.runningRecording(on: "device")?.path == movie.path)
        #expect(try await lookup.runningRecording(on: "idle-device") == nil)

        let plain = BrowserRunGoalSettings(NoTools(), refusal: nil, read: { false }, write: { _ in }, sources: { [] })
        let plainLookup = try #require((plain as any RemoteToolRunner) as? any RemoteRecordingLookup)
        let refusal = await #expect(throws: RemoteToolRefusal.self) {
            try await plainLookup.runningRecording(on: "device")
        }
        #expect(refusal?.message == "This runner cannot tell which recording runs.")
    }
}
