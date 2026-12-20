import Foundation
import Testing
import os
@testable import TetherDaemonCore
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// One person per device in the standalone daemon: on with `--device-sessions` or a hub, with the
/// grace period from `--session-grace`. A paired browser that shows a device holds it, and an
/// agent on the daemon's socket is refused it until the agents' own device is released.
@Suite("Device sessions in the daemon")
struct DeviceSessionsDaemonTests {
    private let token = ["TETHER_HUB_TOKEN": "thub_host_env"]

    @Test func sessionsAreOnWhenJoinedOrAskedFor() throws {
        #expect(try !DaemonOptions.parse([], environment: [:]).deviceSessions)
        #expect(try DaemonOptions.parse(["--device-sessions"], environment: [:]).deviceSessions)
        #expect(try DaemonOptions.parse(["--hub", "https://fleet.example.com"], environment: token).deviceSessions)
        #expect(try DaemonOptions.parse([], environment: [:]).sessionGrace == 300)
    }

    @Test(arguments: [("90s", 90.0), ("5m", 300.0), ("1h", 3600.0), ("45", 45.0), ("10s", 10.0)])
    func theGracePeriodTakesADuration(text: String, seconds: TimeInterval) throws {
        #expect(try DaemonOptions.parse(["--session-grace", text], environment: [:]).sessionGrace == seconds)
    }

    @Test(arguments: ["9s", "25h", "five", "5 m", "m", "5d"])
    func aGracePeriodOutOfRangeIsRefused(text: String) throws {
        do {
            _ = try DaemonOptions.parse(["--session-grace", text], environment: [:])
            Issue.record("\(text) was accepted")
        } catch let error as DaemonOptionError {
            #expect(error.message.contains("10s to 24h"), "\(error.message)")
        }
    }

    @Test func theLoadLimitAndTheAgentsCapTakeAValueOrAWord() throws {
        let defaults = try DaemonOptions.parse([], environment: [:])
        #expect(defaults.loadLimit == 80)
        #expect(defaults.agentDevices == nil)
        #expect(try DaemonOptions.parse(["--load-limit", "60"], environment: [:]).loadLimit == 60)
        #expect(try DaemonOptions.parse(["--load-limit", "95%"], environment: [:]).loadLimit == 95)
        #expect(try DaemonOptions.parse(["--load-limit", "off"], environment: [:]).loadLimit == nil)
        #expect(try DaemonOptions.parse(["--agent-devices", "3"], environment: [:]).agentDevices == 3)
        #expect(try DaemonOptions.parse(["--agent-devices", "3", "--agent-devices", "auto"], environment: [:]).agentDevices == nil)
        for wrong in [["--load-limit", "0"], ["--load-limit", "100"], ["--load-limit", "high"], ["--agent-devices", "0"], ["--agent-devices", "65"]] {
            do {
                _ = try DaemonOptions.parse(wrong, environment: [:])
                Issue.record("\(wrong) was accepted")
            } catch let error as DaemonOptionError {
                #expect(error.message.hasPrefix(wrong[0]), "\(error.message)")
            }
        }
    }

    @Test(.timeLimit(.minutes(1))) func aPairedBrowserCanReplayButCannotReclaimAReleasedSession() async throws {
        let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--device-sessions", "--load-limit", "off"])
        let browser = try await pairedBrowser(daemon)
        let device = "FAKE-IPHONE"
        let verify = #"{"mode":"verify","step":{"tap":{"id":"sign-in"}}}"#
        #expect(try await browser.tools().contains { $0.name == "flow_step" })
        browser.show([device])
        let checked = try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"check","step":{"tap":{"id":"sign-in"}}}"#)
        #expect(checked.text == #"{"status":"ready"}"#)
        let executed = try await browser.callTool("flow_step", on: device, argumentsJSON: verify)
        #expect(executed.text.contains(#""status":"passed""#), "\(executed.text)")
        #expect(!executed.text.contains("Sign In"))
        await #expect(throws: RemoteSessionError.self) {
            try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"match","step":{"erase_device":{}}}"#)
        }
        try await browser.endSession(on: device)
        await #expect(throws: RemoteSessionError.self) {
            try await browser.callTool("flow_step", on: device, argumentsJSON: verify)
        }
        browser.close()
        try await daemon.stop()
    }

    @Test(.timeLimit(.minutes(1))) func browserConfirmationCannotReplaceApprovalOnAnUnattendedDaemon() async throws {
        let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--device-sessions", "--load-limit", "off", "--allow", "all"])
        let browser = try await pairedBrowser(daemon)
        let device = "FAKE-IPHONE"
        browser.show([device])
        let tools = try await browser.tools()
        for tool in ["clear_app_data", "uninstall_app"] {
            #expect(!tools.contains { $0.name == tool })
            await #expect(throws: RemoteSessionError.self) {
                try await browser.callTool(tool, on: device, argumentsJSON: #"{"bundle_id":"com.example.Notes"}"#)
            }
        }
        for mode in ["check", "match", "verify"] {
            let result = try await browser.callTool(
                "flow_step", on: device, argumentsJSON: #"{"mode":"\#(mode)","step":{"clear_state":"com.example.Notes"}}"#)
            let report = try #require(JSONSerialization.jsonObject(with: Data(result.text.utf8)) as? [String: Any])
            #expect(report["status"] as? String == (mode == "check" ? "ready" : "failed"))
            if mode != "check" { #expect(report["kind"] as? String == "environment") }
            #expect(!result.text.contains("com.example.Notes"))
        }
        try await browser.endSession(on: device)
        await #expect(throws: RemoteSessionError.self) {
            try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"verify","step":{"clear_state":"com.example.Notes"}}"#)
        }
        browser.close()
        try await daemon.stop()
    }

    @Test(.timeLimit(.minutes(1))) func anAgentIsRefusedTheDeviceABrowserHoldsAndReleasesItsOwn() async throws {
        let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair", "--device-sessions"])
        let browser = try await pairedBrowser(daemon)
        var updates = browser.deviceSessionUpdates().makeAsyncIterator()
        browser.show(["FAKE-IPHONE"])
        _ = try await next(&updates) { $0.contains { $0.deviceId == "FAKE-IPHONE" && $0.holder == .you } }

        let agent = try TestMCP(socket: daemon.socket)
        let info = try agent.initialize()
        let instructions = info["instructions"] as? String ?? ""
        #expect(instructions.contains("release_device"))
        let listed = try agent.request("tools/list")
        let names = (listed["tools"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String }
        #expect(names.contains("release_device"))

        let refused = try result(agent.call("screenshot", arguments: ["device": "FAKE-IPHONE"]))
        #expect(refused.isError)
        #expect(refused.text == "Fake iPhone is in use by Test Browser. Try again later, or use another device.")

        // The agents take the iPad; the browser sees an agent, never its name.
        let booted = try result(agent.call("boot_device", arguments: ["device": "FAKE-IPAD"]))
        #expect(!booted.isError, "\(booted.text)")
        _ = try await next(&updates) { $0.contains { $0.deviceId == "FAKE-IPAD" && $0.holder == .agent(name: nil) } }

        let released = try result(agent.call("release_device", arguments: ["device": "FAKE-IPAD"]))
        #expect(!released.isError)
        #expect(released.text == "Released Fake iPad: anyone can use it now.")
        _ = try await next(&updates) { !$0.contains { $0.deviceId == "FAKE-IPAD" } }
        // The agents' session started the iPad, so it ended by shutting it down.
        for await devices in browser.deviceUpdates() where devices.first(where: { $0.id == "FAKE-IPAD" })?.state == .shutdown {
            break
        }

        browser.close()
        try await daemon.stop()
    }

    /// What an agent leaves running on a device stops when the agents release it: a recording
    /// is finished, its movie kept, and the agent's own stop finds nothing left to stop. What the
    /// agent stopped itself is not stopped again.
    @Test(.timeLimit(.minutes(1))) func whatAnAgentLeftRunningStopsWhenItReleasesTheDevice() async throws {
        let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--device-sessions"])
        _ = try await daemon.event("started")
        let folder = FileManager.default.temporaryDirectory.appending(path: "leftovers-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let agent = try TestMCP(socket: daemon.socket)
        _ = try agent.initialize()
        let phone = "FAKE-IPHONE"
        let movie = { (name: String) in folder.appending(path: name).path(percentEncoded: false) }

        let started = try result(agent.call("start_recording", arguments: ["device": phone, "path": movie("left.mov")]))
        #expect(!started.isError, "\(started.text)")
        #expect(started.text.contains("Call stop_recording"), "\(started.text)")
        let released = try result(agent.call("release_device", arguments: ["device": phone]))
        #expect(released.text == "Released Fake iPhone: anyone can use it now.")
        // The recording was finished with the agents' session: there is nothing left to stop.
        let stopped = try await afterCleanup { try result(agent.call("stop_recording", arguments: ["device": phone])) }
        #expect(stopped.isError, "\(stopped.text)")
        #expect(stopped.text.contains("is not being recorded"), "\(stopped.text)")
        #expect(FileManager.default.fileExists(atPath: movie("left.mov")))

        let again = try result(agent.call("start_recording", arguments: ["device": phone, "path": movie("own.mov")]))
        #expect(!again.isError, "\(again.text)")
        let own = try result(agent.call("stop_recording", arguments: ["device": phone]))
        #expect(!own.isError, "\(own.text)")
        let releasedAgain = try result(agent.call("release_device", arguments: ["device": phone]))
        #expect(releasedAgain.text == "Released Fake iPhone: anyone can use it now.")
        let next = try await afterCleanup { try result(agent.call("start_recording", arguments: ["device": phone, "path": movie("next.mov")])) }
        #expect(!next.isError, "\(next.text)")
        _ = try agent.call("stop_recording", arguments: ["device": phone])
        try await daemon.stop()
    }

    /// The daemon hands what the agents leave running to their session on the device, and takes
    /// off what they stopped themselves.
    @Test func theDaemonKeepsWhatTheAgentsLeftRunningWithTheirSession() async throws {
        let sessions = DeviceSessions { _ in }
        await sessions.update(devices: [SessionDevice(id: "FAKE-IPHONE", name: "Fake iPhone", isRunning: true, isReal: false)])
        let holds = DaemonDeviceHolds(sessions: sessions)
        #expect(await holds.agentCall(deviceID: "FAKE-IPHONE") == nil)
        let stopped = OSAllocatedUnfairLock(initialState: [String]())
        for kind in ["network", "buffer"] {
            #expect(await holds.leaveCleanup(deviceID: "FAKE-IPHONE", kind: kind) { stopped.withLock { $0.append(kind) } })
        }
        await holds.removeCleanup(deviceID: "FAKE-IPHONE", kind: "network")
        #expect(await holds.release(deviceID: "FAKE-IPHONE"))
        await sessions.finishCleanup("FAKE-IPHONE")
        #expect(stopped.withLock { $0 } == ["buffer"])
        // A start that comes up after the agents' session ended is stopped at once, and says so.
        #expect(!(await holds.leaveCleanup(deviceID: "FAKE-IPHONE", kind: "late") { stopped.withLock { $0.append("late") } }))
        await sessions.finishCleanup("FAKE-IPHONE")
        #expect(stopped.withLock { $0 } == ["buffer", "late"])
    }

    @Test(.timeLimit(.minutes(1))) func withoutSessionsAnAgentAndABrowserShareADevice() async throws {
        let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair"])
        let browser = try await pairedBrowser(daemon)
        browser.show(["FAKE-IPHONE"])
        let agent = try TestMCP(socket: daemon.socket)
        let info = try agent.initialize()
        let instructions = info["instructions"] as? String ?? ""
        #expect(!instructions.contains("release_device"))
        let shot = try result(agent.call("screenshot", arguments: ["device": "FAKE-IPHONE"]))
        #expect(!shot.isError, "\(shot.text)")
        let shown = try await browser.callTool("describe_ui", on: "FAKE-IPHONE")
        #expect(!shown.isError, "\(shown.text)")
        browser.close()
        try await daemon.stop()
    }

    private func result(_ result: [String: Any]) -> (isError: Bool, text: String) {
        let content = result["content"] as? [[String: Any]] ?? []
        let text = content.compactMap { $0["text"] as? String }.joined(separator: "\n")
        return (result["isError"] as? Bool ?? false, text)
    }

    /// The answer to `call` once the device is no longer being cleaned up after the last session.
    private func afterCleanup(
        _ call: () throws -> (isError: Bool, text: String)
    ) async throws -> (isError: Bool, text: String) {
        for _ in 0..<100 {
            let answer = try call()
            guard answer.text.contains("is being cleaned up") else { return answer }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw TestFailure("The device stayed in cleanup.")
    }

    /// The next device session list that `matches`, failing the test if the stream ends first.
    private func next(
        _ updates: inout AsyncStream<[RemoteDeviceSession]>.Iterator,
        where matches: ([RemoteDeviceSession]) -> Bool
    ) async throws -> [RemoteDeviceSession] {
        while let sessions = await updates.next() {
            if matches(sessions) { return sessions }
        }
        throw TestFailure("The device sessions stopped before the expected state.")
    }
}
