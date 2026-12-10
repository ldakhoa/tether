import Foundation
import Synchronization
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A tool runner with network capture: `network_start` and `network_stop` turn a device's
/// capture on and off, and `network_status` reports it as the core's JSON does.
final class FakeNetworkRunner: RemoteToolRunner {
    private struct State {
        var calls: [RemoteToolCall] = []
        var capturing: Set<String> = []
    }

    private let state = Mutex(State())

    var calls: [RemoteToolCall] { state.withLock { $0.calls } }
    func capturing(_ device: String) -> Bool { state.withLock { $0.capturing.contains(device) } }
    /// Capture started some other way, as from the Mac's Network tab.
    func startOnTheMac(_ device: String) { state.withLock { _ = $0.capturing.insert(device) } }

    func tools() async -> [RemoteTool] {
        ["list_apps", "network_status", "network_start", "network_stop", "network_requests"].map {
            RemoteTool(name: $0, title: $0)
        }
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        state.withLock { state in
            state.calls.append(call)
            switch call.tool {
            case "network_status":
                return RemoteToolOutput(text: #"{"capturing":\#(state.capturing.contains(call.deviceID))}"#)
            case "network_start":
                state.capturing.insert(call.deviceID)
                return RemoteToolOutput(text: "Started.")
            case "network_stop":
                state.capturing.remove(call.deviceID)
                return RemoteToolOutput(text: "Stopped.")
            default:
                return RemoteToolOutput(text: "{}")
            }
        }
    }
}

private func refusal(_ body: () async throws -> Void) async -> RemoteError? {
    do {
        try await body()
    } catch RemoteSessionError.failed(let error) {
        return error
    } catch {
        Issue.record("unexpected error \(error)")
    }
    return nil
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserNetworkCaptureTests {
    @Test func networkToolsWaitForTheirOwnSetting() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }

        #expect(!loop.server.allowsBrowserNetworkCapture)
        #expect(try await session.tools().map(\.name) == ["list_apps"])
        let error = await refusal { _ = try await session.callTool("network_start", on: "FAKE-IPHONE") }
        #expect(error?.code == .unsupported)
        #expect(error?.message.contains("Allow Network Capture in the Browser") == true)
        #expect(runner.calls.isEmpty)

        loop.server.setAllowsBrowserNetworkCapture(true)
        #expect(try await session.tools().map(\.name).contains("network_requests"))
        _ = try await session.callTool("network_requests", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json"}"#)
        _ = try await session.callTool("list_apps", on: "FAKE-IPHONE")
        #expect(runner.calls.map(\.allowsNetworkCapture) == [true, false])
    }

    @Test func aCaptureTheBrowserStartedStopsOnceItHasBeenGoneAWhile() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.milliseconds(300))
        let session = try await loop.pairedSession()
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        #expect(runner.capturing("FAKE-IPHONE"))

        session.close()
        try await eventually("the capture to stop") { !runner.capturing("FAKE-IPHONE") }
        let stop = try #require(runner.calls.last)
        #expect(stop.tool == "network_stop" && stop.allowsNetworkCapture)
        #expect(stop.clientID == loop.credentials.clientID)
    }

    @Test func aReloadWithinTheGraceKeepsTheCapture() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.milliseconds(500))
        let first = try await loop.pairedSession()
        _ = try await first.callTool("network_start", on: "FAKE-IPHONE")
        first.close()
        let second = try await loop.pairedSession()
        defer { second.close() }
        try await Task.sleep(for: .milliseconds(900))
        #expect(runner.capturing("FAKE-IPHONE"))
        #expect(!runner.calls.contains { $0.tool == "network_stop" })

        // Stopping it from the page ends the browser's claim on it.
        _ = try await second.callTool("network_stop", on: "FAKE-IPHONE")
        _ = try await second.callTool("network_start", on: "FAKE-IPHONE")
        #expect(runner.capturing("FAKE-IPHONE"))
    }

    @Test func aCaptureStartedOnTheMacIsNeverStoppedByABrowser() async throws {
        let runner = FakeNetworkRunner()
        runner.startOnTheMac("FAKE-IPHONE")
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.milliseconds(100))
        let session = try await loop.pairedSession()
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        session.close()
        try await Task.sleep(for: .milliseconds(500))
        #expect(runner.capturing("FAKE-IPHONE"))
        loop.server.setAllowsBrowserNetworkCapture(false)
        try await Task.sleep(for: .milliseconds(200))
        #expect(runner.capturing("FAKE-IPHONE"))
    }

    @Test func turningCaptureOffStopsWhatBrowsersStarted() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        let session = try await loop.pairedSession()
        defer { session.close() }
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        loop.server.setAllowsBrowserNetworkCapture(false)
        try await eventually("the capture to stop") { !runner.capturing("FAKE-IPHONE") }
        #expect(try await session.tools().map(\.name) == ["list_apps"])
    }
}
