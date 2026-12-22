import Dispatch
import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
@testable import TetherDaemonCore
import TetherHost
import TetherRecording

/// Supply the capabilities of the app without linking SwiftUI or launching a window.
private final class AppControls: AgentWindowControl, AgentAppControl, AgentBrowserControl, AgentDeviceHolds {
    // The app can join Fleet at runtime. Its device holds are present even before it joins.
    func agentCall(deviceID: String) async -> String? { nil }
    // This fixture never joins Fleet. Its local recordings end when the host stops.
    func claimWork(deviceID: String) async -> AgentWorkAdmission {
        .allowed(AgentWorkPermit(renew: { nil }) { { _ in true } })
    }
    func release(deviceID: String) async -> Bool { false }
    func perform(_ action: AgentWindowAction, on device: DeviceID) async throws -> String { action.rawValue }
    func settings() async throws -> [AgentSetting] { [] }
    func change(_ key: String, to value: String) async throws -> String { throw CancellationError() }
    func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport { throw CancellationError() }
    func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing {
        throw CancellationError()
    }
}

/// A client of a host that runs in this process. Such a host answers on Swift's concurrency threads,
/// so a read that blocks one of them can keep it from answering: on a Mac with three cores, the three
/// cases of one test held every suite up until their reads timed out. These wait on a queue instead.
private final class HostClient: @unchecked Sendable {
    private let queue = DispatchQueue(label: "HostClient")
    /// Used on `queue` only.
    private let client: TestMCP

    init(_ host: TetherHost) throws {
        client = try TestMCP(socket: host.agentServer.socketURL)
    }

    func initialize() async throws -> [String: Any] {
        try await answer { try $0.initialize() }
    }

    func listed() async throws -> Set<String> {
        try names(await answer { try $0.request("tools/list") })
    }

    func call(_ name: String, arguments: [String: any Sendable] = [:]) async throws -> [String: Any] {
        try await answer { try $0.call(name, arguments: arguments) }
    }

    private func answer(
        _ request: @escaping @Sendable (TestMCP) throws -> [String: Any]
    ) async throws -> [String: Any] {
        let data = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Data, any Error>) in
            queue.async {
                continuation.resume(with: Result { try JSONSerialization.data(withJSONObject: request(self.client)) })
            }
        }
        return try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }
}

private func names(_ list: [String: Any]) throws -> Set<String> {
    Set(try #require(list["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String })
}

private func appHost(
    in directory: URL, headless: Bool, backend: FakeBackend? = nil, reviews: (any ReviewHostProvider)? = nil
) async throws -> TetherHost {
    let controls = AppControls()
    let registry = DeviceRegistry(backends: [backend ?? FakeBackend(makeSession: {
        FakeSession(device: $0, pixelSize: CGSize(width: 320, height: 640), scale: 1)
    })])
    await registry.refresh()
    let host = TetherHost(
        registry: registry, approvals: FixedApprovalProvider(.deny), handoff: FixedHandoffProvider(.declined),
        recordingOptions: { RecordingOptions(directory: directory, writeIndex: IndexedRecordingService.writesIndex) },
        networkDirectory: directory.appending(path: "Network"),
        socketURL: directory.appending(path: "mcp.sock"), serverVersion: "test",
        helper: directory.appending(path: "tether-mcp")
    ) { options in
        options.app = controls
        options.window = controls
        options.browser = controls
        options.deviceHolds = controls
        options.headless = headless
        options.buildHistoryStore = directory.appending(path: "Builds.json")
        options.reviews = reviews
        options.reviewsFolder = directory.appending(path: "Reviews")
        options.runGoalConfig = directory.appending(path: "run-goal.json")
    }
    if headless { await registry.observeLifecycle(host.agentServer) }
    #expect(host.agentServer.status == .stopped)
    #expect(!FileManager.default.fileExists(atPath: host.agentServer.socketURL.path))
    try await host.agentServer.start()
    return host
}

@Test(arguments: [DeviceKind.simulator, .emulator, .physical])
func anExternalReplacementStartsWithItsOwnScreen(kind: DeviceKind) async throws {
    let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    var phone = FakeBackend.sampleDevices()[0]
    phone.kind = kind
    if kind == .emulator {
        phone.platform = .android
        phone.emulatorGeneration = "initial"
    }
    var other = FakeBackend.sampleDevices()[1]
    other.state = .booted
    let backend = FakeBackend(devices: [phone, other]) {
        FakeSession(device: $0, pixelSize: CGSize(width: 320, height: 640), scale: 1)
    }
    let host = try await appHost(in: directory, headless: true, backend: backend)
    do {
        let client = try HostClient(host)
        _ = try await client.initialize()
        func diff(on id: DeviceID) async throws -> [String: [[String: Any]]] {
            let result = try await client.call("settle", arguments: ["device": id.rawValue, "format": "json"])
            try #require(result["isError"] as? Bool != true, "\(result)")
            let content = try #require(result["content"] as? [[String: Any]])
            let text = try #require(content.first?["text"] as? String)
            let json = try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
            return try #require(json["diff"] as? [String: [[String: Any]]])
        }
        func newScreen(_ id: DeviceID) async throws -> Bool {
            let changes = try await diff(on: id)
            #expect(changes["removed"]?.isEmpty == true)
            #expect(changes["changed"]?.isEmpty == true)
            return try !#require(changes["added"]).isEmpty
        }
        try #require(try await newScreen(phone.id))
        try #require(try await newScreen(other.id))
        backend.failListings(true)
        await host.registry.refresh()
        #expect(try await !newScreen(phone.id))
        backend.failListings(false)
        if kind == .emulator {
            // A new AVD under the same ID can appear without an intervening gap.
            phone.emulatorGeneration = "replacement"
        } else {
            backend.setDevices([other])
            await host.registry.refresh()
        }
        backend.setDevices([phone, other])
        await host.registry.refresh()
        let fresh = try await newScreen(phone.id)
        #expect(fresh == (kind != .physical))
        #expect(try await !newScreen(other.id))
        #expect(try await !newScreen(phone.id))
    } catch {
        await host.agentServer.stop()
        await host.stopCaptures()
        throw error
    }
    await host.agentServer.stop()
    await host.stopCaptures()
}

private struct BrowserReviewList: Decodable {
    struct Pending: Decodable, Hashable {
        let id: String
        let message: String
    }

    let pending: Set<Pending>
    let reviews: [ReviewSummaryRecord]
}

private struct ReviewReply: Sendable {
    let text: String
    let isError: Bool
}

private func requestReview(socket: URL, device: DeviceID, message: String) -> Task<ReviewReply, any Error> {
    Task {
        // Each waiter owns its connection. TestMCP's blocking reads have a socket timeout.
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global().async {
                do {
                    let client = try TestMCP(socket: socket)
                    _ = try client.initialize()
                    let result = try client.call("request_review", arguments: ["device": device.rawValue, "message": message])
                    guard let content = result["content"] as? [[String: Any]],
                          let text = content.first?["text"] as? String else {
                        throw TestFailure("Missing request_review reply for \(message): \(result)")
                    }
                    continuation.resume(returning: ReviewReply(text: text, isError: result["isError"] as? Bool == true))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }
}

@Test(.timeLimit(.minutes(1))) func replacingAnEmulatorWithdrawsOnlyItsPendingReviews() async throws {
    let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    var original = DeviceDescriptor(
        id: "FAKE-REVIEW-AVD", name: "Fake Review AVD", kind: .emulator, platform: .android,
        osVersion: "36", modelName: "Fake Android", state: .booted, backendID: "fake"
    )
    original.emulatorGeneration = "initial"
    var replacement = original
    replacement.emulatorGeneration = "replacement"
    let other = FakeBackend.sampleDevices()[0]
    let backend = FakeBackend(devices: [original, other])
    let reviewHost = DaemonReviewHost(interactive: true, output: DaemonOutput(json: true)) { true }
    let host = try await appHost(in: directory, headless: true, backend: backend, reviews: reviewHost)

    var requests: [Task<ReviewReply, any Error>] = []
    func ask(on device: DeviceID, _ message: String) -> Task<ReviewReply, any Error> {
        let request = requestReview(socket: host.agentServer.socketURL, device: device, message: message)
        requests.append(request)
        return request
    }
    func stop() async {
        await reviewHost.close()
        await host.agentServer.stop()
        for request in requests { _ = await request.result }
        await host.stopCaptures()
    }
    func browser(_ tool: String, on device: DeviceID, arguments: String) async throws -> AgentRemoteToolOutput {
        try await host.agentServer.callRemoteTool(
            clientID: "test-browser", clientName: "Test Browser", deviceID: device.rawValue, tool: tool,
            argumentsJSON: arguments, timeout: .seconds(20)
        )
    }
    func list(on device: DeviceID) async throws -> BrowserReviewList {
        let result = try await browser("list_reviews", on: device, arguments: #"{"format":"json"}"#)
        try #require(!result.isError, "\(result.text)")
        return try JSONDecoder().decode(BrowserReviewList.self, from: Data(result.text.utf8))
    }
    func waitForPending(_ messages: Set<String>, on device: DeviceID) async throws -> Set<BrowserReviewList.Pending> {
        let deadline = ContinuousClock.now + .seconds(20)
        while true {
            let pending = try await list(on: device).pending
            if Set(pending.map(\.message)) == messages { return pending }
            guard ContinuousClock.now < deadline else {
                throw TestFailure("Expected pending reviews \(messages) on \(device), found \(pending).")
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    do {
        let before = await host.registry.reviewDevices()
        let originalID = try #require(before.first { $0.device.id == original.id }?.registration)
        let first = ask(on: original.id, "Review original checkout")
        let second = ask(on: original.id, "Review original receipt")
        let unrelated = ask(on: other.id, "Review unrelated screen")
        let originalPending = try await waitForPending(["Review original checkout", "Review original receipt"], on: original.id)
        let unrelatedPending = try await waitForPending(["Review unrelated screen"], on: other.id)
        let firstID = try #require(originalPending.first { $0.message == "Review original checkout" }?.id)
        let secondID = try #require(originalPending.first { $0.message == "Review original receipt" }?.id)

        backend.failListings(true)
        backend.setDevices([replacement, other])
        let afterFailure = await host.registry.refresh()
        #expect(afterFailure.first { $0.id == original.id } == original)
        #expect(try await list(on: original.id).pending == originalPending)
        #expect(try await list(on: other.id).pending == unrelatedPending)

        backend.failListings(false)
        let afterReplacement = await host.registry.refresh()
        try #require(afterReplacement.first { $0.id == original.id } == replacement)
        #expect(try await list(on: replacement.id).pending.isEmpty)
        #expect(try await list(on: other.id).pending == unrelatedPending)

        let current = await host.registry.reviewDevices()
        let registration = try #require(current.first { $0.device.id == replacement.id }?.registration)
        #expect(originalID != registration)
        for args in [
            #"{"notes":[{"text":"No registration"}]}"#,
            #"{"device_registration":"\#(originalID)","notes":[{"text":"Old guest"}]}"#,
        ] {
            await #expect(throws: AgentRemoteToolError.self) {
                try await browser("save_review", on: replacement.id, arguments: args)
            }
        }
        #expect(backend.fakeSession(for: replacement.id) == nil)
        #expect(try await list(on: replacement.id).reviews.isEmpty)

        // Try both browser answer paths against the original request IDs after the replacement.
        for arguments in [
            #"{"device_registration":"\#(registration)","request_id":"\#(firstID)","outcome":"approved"}"#,
            #"{"device_registration":"\#(registration)","request_id":"\#(secondID)","notes":[{"text":"Check the receipt"}]}"#,
        ] {
            let error = await #expect(throws: AgentRemoteToolError.self) {
                try await browser("save_review", on: replacement.id, arguments: arguments)
            }
            #expect(error == .failed("No matching pending review request."))
        }
        for request in [first, second] {
            let reply = try await request.value
            #expect(reply.isError)
            #expect(reply.text.localizedCaseInsensitiveContains("withdrawn"), "\(reply.text)")
        }
        #expect(try await list(on: replacement.id).reviews.isEmpty)
        #expect(try await list(on: other.id).pending == unrelatedPending)

        // The standalone terminal must offer Q and have no retired request left to answer.
        let deadline = ContinuousClock.now + .seconds(20)
        while await !reviewHost.answer("approve") {
            guard ContinuousClock.now < deadline else { throw TestFailure("The terminal had no review to approve.") }
            try await Task.sleep(for: .milliseconds(20))
        }
        let unrelatedReply = try await unrelated.value
        #expect(!unrelatedReply.isError)
        #expect(unrelatedReply.text.contains("approved the screen"))
        #expect(try await list(on: other.id).pending.isEmpty)
        #expect(await reviewHost.answer("approve") == false)

        let fresh = ask(on: replacement.id, "Review replacement screen")
        let freshPending = try await waitForPending(["Review replacement screen"], on: replacement.id)
        let freshID = try #require(freshPending.first?.id)
        #expect(!originalPending.map(\.id).contains(freshID))

        let approved = try await browser(
            "save_review", on: replacement.id, arguments: #"{"device_registration":"\#(registration)","request_id":"\#(freshID)","outcome":"approved"}"#
        )
        #expect(!approved.isError, "\(approved.text)")
        let freshReply = try await fresh.value
        #expect(!freshReply.isError)
        #expect(freshReply.text.contains("approved the screen"))
        let saved = try await browser(
            "save_review", on: replacement.id,
            arguments: #"{"device_registration":"\#(registration)","notes":[{"text":"New guest"}],"format":"json"}"#
        )
        #expect(!saved.isError)
        #expect(!saved.text.contains(registration))
        #expect(!saved.text.contains("replacement"))
        #expect(try await list(on: replacement.id).reviews.count == 1)
        #expect(backend.fakeSession(for: replacement.id)?.device.emulatorGeneration == replacement.emulatorGeneration)
        #expect(try await list(on: replacement.id).pending.isEmpty)
    } catch {
        await stop()
        throw error
    }
    await stop()
}

@Test func windowAndHeadlessHostsDifferFromServeOnlyByDeclaredCapabilities() async throws {
    let daemon = try TestDaemon(arguments: ["--device-sessions", "--load-limit", "off"])
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let standalone = try names(client.request("tools/list"))
    #expect(standalone.contains("release_device"))
    try await daemon.stop()

    for headless in [false, true] {
        let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let host = try await appHost(in: directory, headless: headless)
        let client = try HostClient(host)
        let info = try await client.initialize()
        #expect((info["instructions"] as? String)?.contains("Tether is running headless") == headless)
        let appOnly = TetherAgentServer.toolsNeedingApp.filter { !$0.isListed }.map(\.name)
        let expected = standalone.union(headless ? ["export_diagnostics"] : appOnly)
        #expect(try await client.listed() == expected)
        await host.agentServer.stop()
        await host.stopCaptures()
    }
}

@Test func aTapThroughMCPLandsInBothTheWindowRecordingAndTheRollingBuffer() async throws {
    let directory = URL(filePath: "/tmp/host-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    let host = try await appHost(in: directory, headless: false)
    let client = try HostClient(host)
    _ = try await client.initialize()
    let session = try await host.registry.session(for: "FAKE-IPHONE")
    let recording = try await host.recording.startRecording(of: session, to: nil, writeIndex: true)
    #expect(await host.agentServer.runningRecording(on: "FAKE-IPHONE") == recording.url)
    let start = try await client.call("buffer_start", arguments: ["device": "FAKE-IPHONE"])
    try #require(start["isError"] as? Bool != true, "\(start)")
    let tap = try await client.call("tap", arguments: ["device": "FAKE-IPHONE", "x": 80, "y": 320])
    try #require(tap["isError"] as? Bool != true, "\(tap)")
    let result = try await host.recording.finishRecording(deviceID: "FAKE-IPHONE")
    let index = try RecordingIndexReader.read(from: #require(result.indexURL))
    #expect(index.events.map(\.kind) == [.tap])
    #expect(index.events.first?.x == 0.25)
    #expect(index.events.first?.y == 0.5)
    let timeline = try await client.call("buffer_list", arguments: ["device": "FAKE-IPHONE"])
    let content = try #require(timeline["content"] as? [[String: Any]])
    let text = try #require(content.first?["text"] as? String)
    let buffer = try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    let events = try #require(buffer["events"] as? [[String: Any]])
    let input = try #require(events.first?["input"] as? [String: Any])
    #expect(events.count == 1)
    #expect(input["kind"] as? String == "tap")
    #expect(input["x"] as? Double == 0.25)
    #expect(input["y"] as? Double == 0.5)
    await host.agentServer.stop()
    await host.stopCaptures()
}

@Test func openingAnotherHostKeepsTheDaemonAndItsActiveSessionIntact() async throws {
    let daemon = try TestDaemon()
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let state = daemon.socket.appendingPathExtension("state")
    let owner = try Data(contentsOf: state)
    let second = TetherAgentServer(
        registry: DeviceRegistry(backends: []), approvals: FixedApprovalProvider(.deny),
        socketURL: daemon.socket, serverVersion: "test"
    )
    #expect(try Data(contentsOf: state) == owner)
    let error = await #expect(throws: TetherAgentServerError.self) { try await second.start() }
    #expect(error?.kind == .alreadyRunning)
    await second.stop()
    #expect(try Data(contentsOf: state) == owner)
    #expect(try client.call("list_devices")["isError"] as? Bool != true)
    try await daemon.stop()
    try await second.start()
    #expect(second.status == .running(clientCount: 0))
    await second.stop()
}
