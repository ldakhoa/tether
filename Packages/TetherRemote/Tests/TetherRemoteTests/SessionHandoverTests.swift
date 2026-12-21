import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// What one person started on a device must end with their session, before the next person gets
/// the device: a picture of it, a recording, a network capture and a tool call under way.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct SessionHandoverTests {
    private static let phone = "FAKE-IPHONE"
    private static let ana = FleetMember(id: "member-a", name: "Ana")
    private static let ben = FleetMember(id: "member-b", name: "Ben")

    /// Tools that keep working on a device after the call that started them, as the core's do.
    private final class Runner: RemoteToolRunner, RemoteRecordingLookup {
        private struct State {
            /// Device to the movie its recording writes.
            var recording: [String: URL] = [:]
            var movies = 0
            var lastMovie: URL?
            /// Stopping a recording that is not running fails, as it does in the core.
            var strictStop = false
            var capturing: Set<String> = []
            /// What each device's capture recorded, and when each request started.
            var requests: [String: [(url: String, at: Date)]] = [:]
            var started: [String] = []
            var finished: [String] = []
            var released = false
            /// Starting a recording or a capture takes effect, then fails, as a call given up on
            /// while the device acted does.
            var startsThenFails = false
            /// Devices erased, whose network settings can no longer be put back.
            var erased: Set<String> = []
        }

        private let state = Mutex(State())
        private let movie: URL

        /// Movies are written next to `movie`, numbered.
        init(movie: URL) { self.movie = movie }

        func recording(_ device: String) -> Bool { state.withLock { $0.recording[device] != nil } }
        func capturing(_ device: String) -> Bool { state.withLock { $0.capturing.contains(device) } }
        func started(_ tool: String) -> Bool { state.withLock { $0.started.contains(tool) } }
        func startedCount(_ tool: String) -> Int { state.withLock { $0.started.filter { $0 == tool }.count } }
        func finishedCount(_ tool: String) -> Int { state.withLock { $0.finished.filter { $0 == tool }.count } }
        func finished(_ tool: String) -> Bool { state.withLock { $0.finished.contains(tool) } }
        func release() { state.withLock { $0.released = true } }
        func failStopWhenNotRecording() { state.withLock { $0.strictStop = true } }
        func failAfterStarting() { state.withLock { $0.startsThenFails = true } }
        /// Someone at the Mac, or an agent, stops the recording, past the browser.
        func stopRecordingOnMac(_ device: String) { state.withLock { _ = $0.recording.removeValue(forKey: device) } }
        /// Someone at the Mac, or an agent, starts a recording, past the browser.
        func startRecordingOnMac(_ device: String) { record(device) }
        /// Someone at the Mac starts a capture, past the browser.
        func startCaptureOnMac(_ device: String) { state.withLock { _ = $0.capturing.insert(device) } }
        /// Someone at the Mac stops the capture, past the browser.
        func stopCaptureOnMac(_ device: String) { state.withLock { _ = $0.capturing.remove(device) } }

        /// The app on `device` loads `url`, which a capture running there records.
        func traffic(_ device: String, _ url: String) {
            state.withLock { state in
                if state.capturing.contains(device) { state.requests[device, default: []].append((url, Date())) }
            }
        }

        func runningRecording(on deviceID: String) async throws -> URL? {
            state.withLock { $0.recording[deviceID] }
        }

        private func record(_ device: String) {
            let movie = self.movie
            state.withLock { state in
                state.movies += 1
                state.recording[device] = movie.deletingPathExtension().appendingPathExtension("\(state.movies).mp4")
            }
        }

        func tools() async -> [RemoteTool] {
            [
                "start_recording", "stop_recording", "network_status", "network_start", "network_stop", "network_requests",
                "network_clear", "clear_app_data", "set_location", "erase_device",
            ].map { RemoteTool(name: $0, title: $0) }
        }

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            state.withLock { $0.started.append(call.tool) }
            switch call.tool {
            case "start_recording":
                record(call.deviceID)
                if state.withLock({ $0.startsThenFails }) { throw RemoteToolRefusal("start_recording took too long.") }
                return RemoteToolOutput(text: "Recording Test iPhone.")
            case "stop_recording":
                let (running, strict, last) = state.withLock { state in
                    (state.recording.removeValue(forKey: call.deviceID), state.strictStop, state.lastMovie)
                }
                guard let file = running ?? (strict ? nil : last ?? movie) else {
                    throw RemoteToolRefusal("Device \(call.deviceID) is not being recorded.")
                }
                try Data("movie".utf8).write(to: file)
                state.withLock { $0.lastMovie = file }
                return RemoteToolOutput(text: #"{"file":"\#(file.path)","message":"Saved the recording of Test iPhone."}"#)
            case "network_status":
                return RemoteToolOutput(text: #"{"capturing":\#(capturing(call.deviceID))}"#)
            case "network_start":
                state.withLock { _ = $0.capturing.insert(call.deviceID) }
                if state.withLock({ $0.startsThenFails }) { throw RemoteToolRefusal("network_start took too long.") }
                return RemoteToolOutput(text: "Started.")
            case "network_stop":
                // As the Mac's capture service does: the capture stops even when the device's
                // network settings cannot be put back, and the stop then fails.
                let erased = state.withLock { state in
                    state.capturing.remove(call.deviceID)
                    return state.erased.contains(call.deviceID)
                }
                if erased { throw RemoteToolRefusal("Test iPhone is not running.") }
                return RemoteToolOutput(text: "Stopped.")
            case "network_requests":
                // As the core does: a caller with a session sees what was recorded since it began.
                let requests = state.withLock { $0.requests[call.deviceID, default: []] }
                    .filter { request in call.networkSince.map { request.at > $0 } ?? true }
                return RemoteToolOutput(text: requests.map(\.url).joined(separator: "\n"))
            case "network_clear":
                state.withLock { $0.requests[call.deviceID] = nil }
                return RemoteToolOutput(text: "Cleared.")
            case "erase_device":
                // The recording ends with the device; the movie stays as far as it got.
                state.withLock { state in
                    _ = state.recording.removeValue(forKey: call.deviceID)
                    state.erased.insert(call.deviceID)
                }
                return RemoteToolOutput(text: "Erased.")
            case "clear_app_data":
                // Waits for someone at the Mac to allow it, then acts on the device.
                while !state.withLock({ $0.released }) { try await Task.sleep(for: .milliseconds(5)) }
                try Task.checkCancellation()
                state.withLock { $0.finished.append(call.tool) }
                return RemoteToolOutput(text: "Cleared.")
            case "set_location":
                // Already acting on the device, and slow to notice it was withdrawn.
                while !state.withLock({ $0.released }) { try? await Task.sleep(for: .milliseconds(5)) }
                state.withLock { $0.finished.append(call.tool) }
                return RemoteToolOutput(text: "Moved.")
            default:
                return RemoteToolOutput(text: "{}")
            }
        }
    }

    /// Two members' browsers on one Mac that keeps sessions.
    private struct Pair {
        let loop: BrowserLoopback
        let runner: Runner
        let sessions: DeviceSessions
        let ana: RemoteSession
        let ben: RemoteSession

        init(clock: any SessionClock = SystemSessionClock(), backend: (any DeviceBackend)? = nil) async throws {
            let movie = FileManager.default.temporaryDirectory.appending(path: "SessionHandoverTests-\(UUID().uuidString).mp4")
            runner = Runner(movie: movie)
            sessions = DeviceSessions(clock: clock) { _ in }
            loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: sessions, backend: backend)
            loop.server.setAllowsBrowserNetworkCapture(true)
            ana = try await Self.browser(of: SessionHandoverTests.ana, on: loop)
            ben = try await Self.browser(of: SessionHandoverTests.ben, on: loop)
        }

        func close() {
            ana.close()
            ben.close()
            loop.cleanUp()
        }

        func hold(_ session: RemoteSession, as member: FleetMember, device: String = SessionHandoverTests.phone) async throws {
            // A page that ended its session asks again by leaving the device and coming back.
            session.show([])
            session.show([device])
            try await HostSessionsTests.eventuallyAsync("\(member.name) to hold \(device)") {
                await sessions.state(of: device)?.holder.person?.memberID == member.id
            }
        }

        /// Whether `member` holds the phone after asking for it and waiting a moment.
        func gets(_ session: RemoteSession, as member: FleetMember) async throws -> Bool {
            session.show([])
            session.show([SessionHandoverTests.phone])
            try await Task.sleep(for: .milliseconds(300))
            return await sessions.state(of: SessionHandoverTests.phone)?.holder.person?.memberID == member.id
        }

        private static func browser(of member: FleetMember, on loop: BrowserLoopback) async throws -> RemoteSession {
            guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else {
                throw TestFailure("pairing did not open")
            }
            let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "\(member.name)'s Browser")
            return try await RemoteSession.open(
                endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: loop.httpPort)!),
                connection: try RemoteClientConnection.pair(config: credentials.config, code: code),
                credentials: credentials, timeout: .seconds(10), channel: loop.webSocketChannel(origin: loop.origin)
            )
        }
    }

    /// Frames of `stream`, counted as they arrive.
    private static func count(_ stream: RemoteStream) -> (frames: Shared<Int>, task: Task<Void, Never>) {
        let frames = Shared(0)
        let task = Task {
            for await event in stream.events {
                guard case .frame(let frame) = event else { continue }
                stream.didDisplay(frame)
                frames.withLock { $0 += 1 }
            }
        }
        return (frames, task)
    }

    /// Draws on the phone for a second and returns how many more frames arrived.
    private static func framesWhileDrawing(_ fleet: HostSessionsTests.Fleet, _ frames: Shared<Int>) async throws -> Int {
        let display = try fleet.loop.session().fakeDisplay
        let before = frames.withLock { $0 }
        for step in 0..<20 {
            display.render(touch: CGPoint(x: 20 + step * 5, y: 60))
            try await Task.sleep(for: .milliseconds(50))
        }
        return frames.withLock { $0 } - before
    }

    @Test func aLateFingerLiftCannotClaimAnotherSession() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let client = pair.ana.core
        let id = Self.phone
        let down = RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)
        let lift = RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.75)
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        try await pair.hold(pair.ana, as: Self.ana)
        client.send(.touches(deviceId: id, touches: [down]))
        client.send(.touches(deviceId: id, touches: [lift]))
        try await eventually("the matching lift to reach the phone") {
            device.events.contains { if case .touch(.cancelled, _) = $0 { true } else { false } }
        }
        client.send(.touches(deviceId: id, touches: [down]))
        try await eventually("a second finger to reach the phone") {
            device.events.filter { if case .touch(.began, _) = $0 { true } else { false } }.count == 2
        }
        try await pair.ana.endSession(on: id)
        try #require(await pair.sessions.state(of: id) == nil)
        client.send(.touches(deviceId: id, touches: [lift]))
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id) == nil)
        try await pair.hold(pair.ana, as: Self.ana)
        client.send(.touches(deviceId: id, touches: [lift]))
        // A new finger on the same connection does not own the old finger's lift.
        client.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 1, phase: .began, x: 0.5, y: 0.5)]))
        client.send(.touches(deviceId: id, touches: [lift]))
        client.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 1, phase: .ended, x: 0.5, y: 0.5)]))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }
        #expect(Self.recordedTouches(in: device).last?.phase == .ended)
        #expect(device.events.filter { if case .touch(.cancelled, _) = $0 { true } else { false } }.count == 1)
    }

    @Test func inputFromAReleasedWatchCannotOpenTheDevice() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let id = Self.phone
        let client = pair.ana.core
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        let request = StreamRequest(deviceId: id, maxFps: 20, maxLongSide: 576, codecs: [.mjpeg])
        try #require(await pair.sessions.agentCall(id) == nil)
        let other = "FAKE-IPAD"
        client.send(.showDeviceViews(deviceIds: [other, id], previewIds: [id]))
        let result = try await client.request { .previewStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = result else { throw TestFailure("missing watched picture") }
        let otherHold = try #require(await pair.sessions.state(of: other)?.sessionID)
        let stream = try #require(client.stream(info.streamId))
        try #require(await pair.sessions.agentDone(id))
        try #require(await pair.sessions.state(of: id) == nil)
        // Input queued while watching can arrive after the release.
        let down = RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)
        pair.ana.press(.home, on: id)
        client.send(.touches(deviceId: id, touches: [down]))
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id) == nil)
        #expect(!stream.isEnded)
        #expect(await pair.sessions.state(of: other)?.sessionID == otherHold)
        #expect(!device.events.contains(.button(.home)))
        #expect(Self.recordedTouches(in: device).isEmpty)

        pair.ana.show([other, id])
        _ = try await client.request { .listTools(requestId: $0) }
        try #require(await pair.sessions.state(of: id)?.holder.person?.memberID == Self.ana.id)
        pair.ana.press(.home, on: id)
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }
        try await eventually("the newly requested Home press") { device.events.contains(.button(.home)) }
        #expect(device.events.filter { $0 == .button(.home) }.count == 1)
        #expect(Self.recordedTouches(in: device).isEmpty)
        #expect(await pair.sessions.state(of: other)?.sessionID == otherHold)
    }

    @Test func anAutomaticBrowserPreviewCannotOpenAReleasedDevice() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let client = pair.ana.core
        let id = Self.phone
        let request = StreamRequest(deviceId: id, maxFps: 20, maxLongSide: 576, codecs: [.mjpeg])
        try #require(pair.ana.protocolVersion >= 15)
        try #require(await pair.sessions.agentCall(id) == nil)
        client.send(.showDeviceViews(deviceIds: [id], previewIds: [id]))
        let watching = try await client.request { .previewStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = watching else { throw TestFailure("missing spectator stream") }
        let stream = try #require(client.stream(info.streamId))
        #expect(await pair.sessions.state(of: id)?.holder == .anAgent)
        try #require(await pair.sessions.agentDone(id))
        try #require(await pair.sessions.state(of: id) == nil)
        // A replacement requested from the old report must not take the free device.
        let stale = try await client.request { .previewStream(requestId: $0, request: request) }
        guard case .failed(let error) = stale else { throw TestFailure("opened a stale preview") }
        #expect(error.code == .busy)
        #expect(!stream.isEnded)
        #expect(await pair.sessions.state(of: id) == nil)

        // Re-adding the free device as a preview also leaves it free. A subsequent explicit
        // opening needs to work even when the set of visible devices did not change.
        pair.ana.show([])
        client.send(.showDeviceViews(deviceIds: [id], previewIds: [id]))
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id) == nil)
        pair.ana.show([id])
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id)?.holder.person?.memberID == Self.ana.id)
    }

    @Test func takingControlOpensAFreshPictureAfterBothSpectatorStreamsEnd() async throws {
        let fleet = try await HostSessionsTests.Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser", member: Self.ana)
        let (ben, _) = try await fleet.pair("Ben's Browser", member: Self.ben)
        defer { ana.close(); ben.close() }
        try #require(await fleet.sessions.agentCall(Self.phone) == nil)
        let mine = try await ana.startStream(deviceID: Self.phone)
        let other = try await ben.startStream(deviceID: Self.phone)
        let (frames, reader) = Self.count(mine)
        let (others, second) = Self.count(other)
        defer { reader.cancel(); second.cancel() }
        #expect(try await Self.framesWhileDrawing(fleet, frames) > 0)
        #expect(others.withLock { $0 } > 0)

        let offer = try #require(ana.takeoverOffer(for: Self.phone))
        try await ana.takeOver(offer)
        #expect(await fleet.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ana.id)
        try await eventually("both spectator streams to end") { mine.isEnded && other.isEnded }
        #expect(await HostSessionsTests.failure { _ = try await ben.startStream(deviceID: Self.phone) }?.code == .busy)

        let fresh = try await ana.startStream(deviceID: Self.phone)
        let (picture, watching) = Self.count(fresh)
        defer { watching.cancel() }
        #expect(try await Self.framesWhileDrawing(fleet, picture) > 0)
        try await ana.endSession(on: Self.phone)
        try await eventually("Ana's new picture to end with her session") { fresh.isEnded }
    }

    @Test func watchingAnAgentEndsWhenTheNextPersonTakesTheDevice() async throws {
        let fleet = try await HostSessionsTests.Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser", member: Self.ana)
        let (ben, _) = try await fleet.pair("Ben's Browser", member: Self.ben)
        defer { ana.close(); ben.close() }
        #expect(await fleet.sessions.agentCall(Self.phone) == nil)
        let stream = try await ana.startStream(deviceID: Self.phone)
        let (frames, reader) = Self.count(stream)
        defer { reader.cancel() }
        #expect(try await Self.framesWhileDrawing(fleet, frames) > 0, "Ana watches the agent")

        #expect(await fleet.sessions.agentDone(Self.phone))
        ben.show([Self.phone])
        try await HostSessionsTests.eventuallyAsync("Ben to hold the phone") {
            await fleet.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ben.id
        }
        // Ana may not open a picture of Ben's phone now, so the one she has must be gone too.
        #expect(await HostSessionsTests.failure { _ = try await ana.startStream(deviceID: Self.phone) }?.code == .busy)
        let seen = try await Self.framesWhileDrawing(fleet, frames)
        #expect(seen == 0, "Ana received \(seen) frames of Ben's session")
        #expect(stream.isEnded)
    }

    /// Nobody contests the device: the agent lets it go and no one else takes it. The person who
    /// watched it keeps the picture.
    @Test func watchingAnAgentGoesOnWhenTheAgentLetsAnUncontestedDeviceGo() async throws {
        let fleet = try await HostSessionsTests.Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser", member: Self.ana)
        defer { ana.close() }
        #expect(await fleet.sessions.agentCall(Self.phone) == nil)
        let stream = try await ana.startStream(deviceID: Self.phone)
        let (frames, reader) = Self.count(stream)
        defer { reader.cancel() }
        #expect(try await Self.framesWhileDrawing(fleet, frames) > 0)

        #expect(await fleet.sessions.agentDone(Self.phone))
        #expect(try await Self.framesWhileDrawing(fleet, frames) > 0, "Ana's picture ended though nobody took the phone")
        #expect(!stream.isEnded)
    }

    @Test func aDeviceNoLongerShownStopsStreamingOnceSomeoneElseHoldsIt() async throws {
        let fleet = try await HostSessionsTests.Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser", member: Self.ana)
        let (ben, _) = try await fleet.pair("Ben's Browser", member: Self.ben)
        defer { ana.close(); ben.close() }
        ana.show([Self.phone])
        let stream = try await ana.startStream(deviceID: Self.phone)
        let (frames, reader) = Self.count(stream)
        defer { reader.cancel() }
        #expect(try await Self.framesWhileDrawing(fleet, frames) > 0)

        // Ana's page says it shows nothing, but leaves the stream open.
        ana.show([])
        try await eventually("an offer") { ben.takeoverOffer(for: Self.phone) != nil }
        try await ben.takeOver(try #require(ben.takeoverOffer(for: Self.phone)))
        #expect(await fleet.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ben.id)
        let seen = try await Self.framesWhileDrawing(fleet, frames)
        #expect(seen == 0, "Ana received \(seen) frames of Ben's session")
        #expect(stream.isEnded)
    }

    @Test func aRecordingEndsWithTheSessionThatStartedIt() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("start_recording", on: Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        try await pair.hold(pair.ben, as: Self.ben)
        try await Task.sleep(for: .milliseconds(300))
        #expect(!pair.runner.recording(Self.phone), "Ana's recording goes on while Ben uses the phone")

        try await pair.ben.endSession(on: Self.phone)
        try await pair.hold(pair.ana, as: Self.ana)
        let stopped = try await pair.ana.callTool("stop_recording", on: Self.phone)
        #expect(!stopped.text.contains("download"), "Ana is handed a movie of Ben's session: \(stopped.text)")
    }

    @Test func aNetworkCaptureEndsWithTheSessionThatStartedIt() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        try await pair.hold(pair.ben, as: Self.ben)
        try await Task.sleep(for: .milliseconds(300))
        #expect(!pair.runner.capturing(Self.phone), "Ana's capture goes on while Ben uses the phone")
    }

    @Test func aToolCallWaitingForApprovalEndsWithItsSession() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("clear_app_data", on: Self.phone, argumentsJSON: #"{"bundle_id":"com.example.notes"}"#) }
        try await eventually("the call to wait") { pair.runner.started("clear_app_data") }
        try await ana.endSession(on: Self.phone)
        try await pair.hold(pair.ben, as: Self.ben)
        pair.runner.release()
        _ = await call.result
        #expect(!pair.runner.finished("clear_app_data"), "Ana's call cleared an app's data on the phone Ben holds")
    }

    @Test(arguments: [false, true])
    func theNextPersonCannotReadTheRequestsCapturedBefore(stoppedFirst: Bool) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        pair.runner.traffic(Self.phone, "https://example.com/account?token=ana")
        if stoppedFirst { _ = try await pair.ana.callTool("network_stop", on: Self.phone) }
        try await pair.ana.endSession(on: Self.phone)

        try await pair.hold(pair.ben, as: Self.ben)
        let requests = try await pair.ben.callTool("network_requests", on: Self.phone)
        #expect(!requests.text.contains("example.com"), "Ben reads the requests of Ana's session: \(requests.text)")
        #expect(!pair.runner.capturing(Self.phone))
    }

    @Test func aRecordingStoppedElsewhereLeavesTheDeviceUsable() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        pair.runner.failStopWhenNotRecording()
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("start_recording", on: Self.phone)
        pair.runner.stopRecordingOnMac(Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        let unavailable = await pair.sessions.fleetInventory().unavailable[Self.phone]
        #expect(unavailable == nil, "The phone is refused to everyone: \(unavailable ?? "")")
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test func aRecordingSomeoneElseStartedSinceGoesOnAfterTheSession() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("start_recording", on: Self.phone)
        pair.runner.stopRecordingOnMac(Self.phone)
        pair.runner.startRecordingOnMac(Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.recording(Self.phone), "Ana's session stopped the recording the Mac started")
        #expect(await pair.sessions.fleetInventory().unavailable[Self.phone] == nil)

        // Nor is Ana offered the Mac's movie if she stops it in her next session.
        try await pair.hold(pair.ana, as: Self.ana)
        let stopped = try await pair.ana.callTool("stop_recording", on: Self.phone)
        #expect(!stopped.text.contains("download"), "Ana is handed the movie the Mac recorded: \(stopped.text)")
    }

    /// A member can end what records their device without anyone's help, by erasing it; that
    /// must not leave the device refused to everyone.
    @Test func erasingTheDeviceWhileRecordingAndCapturingLeavesItUsable() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        pair.runner.failStopWhenNotRecording()
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("start_recording", on: Self.phone)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        _ = try await pair.ana.callTool("erase_device", on: Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        let unavailable = await pair.sessions.fleetInventory().unavailable[Self.phone]
        #expect(unavailable == nil, "The phone is refused to everyone: \(unavailable ?? "")")
        #expect(!pair.runner.capturing(Self.phone))
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test func aCaptureTheMacRestartedAfterThePageSawItStopGoesOn() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        pair.runner.stopCaptureOnMac(Self.phone)
        _ = try await pair.ana.callTool("network_status", on: Self.phone, argumentsJSON: #"{"format":"json"}"#)
        pair.runner.startCaptureOnMac(Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.capturing(Self.phone), "Ana's session stopped the capture the Mac started")
    }

    @Test(arguments: ["start_recording", "network_start"])
    func aStartThatFailedAfterTakingEffectIsCleanedUp(tool: String) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        pair.runner.failAfterStarting()
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try? await pair.ana.callTool(tool, on: Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        #expect(!pair.runner.recording(Self.phone), "Ana's recording goes on after her session")
        #expect(!pair.runner.capturing(Self.phone), "Ana's capture goes on after her session")
        #expect(await pair.sessions.fleetInventory().unavailable[Self.phone] == nil)
    }

    @Test func theNextPersonCannotReadWhatAMacCaptureRecordedInTheLastSession() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        pair.runner.startCaptureOnMac(Self.phone)
        try await pair.hold(pair.ana, as: Self.ana)
        pair.runner.traffic(Self.phone, "https://example.com/account?token=ana")
        let own = try await pair.ana.callTool("network_requests", on: Self.phone)
        #expect(own.text.contains("token=ana"), "Ana cannot read her own session's requests: \(own.text)")
        try await pair.ana.endSession(on: Self.phone)
        try await pair.hold(pair.ben, as: Self.ben)
        let requests = try await pair.ben.callTool("network_requests", on: Self.phone)
        #expect(!requests.text.contains("token=ana"), "Ben reads the requests of Ana's session: \(requests.text)")
        #expect(pair.runner.capturing(Self.phone), "The capture started at the Mac was stopped")
    }

    @Test func theNextPersonWaitsForACallThatReachedTheDevice() async throws {
        let pair = try await Pair()
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        let ending = Task { try await ana.endSession(on: Self.phone) }
        #expect(try await !pair.gets(pair.ben, as: Self.ben), "Ben got the phone while Ana's call still acted on it")

        pair.runner.release()
        try await ending.value
        _ = await call.result
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test func aCallThatOutlivesItsSessionKeepsTheDeviceFromEveryone() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        let ending = Task { try await ana.endSession(on: Self.phone) }
        try await HostSessionsTests.eventuallyAsync("the phone to be cleaned up") {
            await pair.sessions.fleetInventory().unavailable[Self.phone] != nil
        }

        // Past the call's own minute and the time a withdrawn call is given on top.
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        try await ending.value
        try await HostSessionsTests.eventuallyAsync("the phone to be refused") {
            await pair.sessions.fleetInventory().unavailable[Self.phone]?.contains("could not finish cleaning up") == true
        }
        #expect(try await !pair.gets(pair.ben, as: Self.ben), "Ben got a phone Ana's call may still act on")
        #expect(try await !pair.gets(pair.ana, as: Self.ana))
        call.cancel()
    }

    /// The device is refused only while something of the last session still runs: once the call
    /// that outlived its wait returns, the next person gets the device.
    @Test func aCallThatReturnsLateGivesTheDeviceBack() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        let ending = Task { try await ana.endSession(on: Self.phone) }
        try await HostSessionsTests.eventuallyAsync("the phone to be cleaned up") {
            await pair.sessions.fleetInventory().unavailable[Self.phone] != nil
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        try await ending.value
        try await HostSessionsTests.eventuallyAsync("the phone to be refused") {
            await pair.sessions.fleetInventory().unavailable[Self.phone]?.contains("could not finish cleaning up") == true
        }

        pair.runner.release()
        _ = await call.result
        try await HostSessionsTests.eventuallyAsync("the phone to be free again") {
            await pair.sessions.fleetInventory().unavailable[Self.phone] == nil
        }
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// Remote access stopping waits only briefly for calls still under way, so quitting is not
    /// held up by one that is slow to notice.
    @Test func endingEverySessionWaitsBrieflyForCallsUnderWay() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        defer { call.cancel() }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        let sessions = pair.sessions
        let ended = Shared(false)
        let ending = Task {
            await sessions.endAll()
            ended.withLock { $0 = true }
        }
        try await HostSessionsTests.eventuallyAsync("the phone to be cleaned up") {
            await sessions.fleetInventory().unavailable[Self.phone] != nil
        }
        var waited: TimeInterval = 0
        while !ended.withLock({ $0 }), waited < 120 {
            clock.advance(by: 1)
            waited += 1
            try await Task.sleep(for: .milliseconds(20))
        }
        await ending.value
        #expect(waited <= DeviceSessions.handoverWait + 2, "Stopping waited \(waited) seconds for a call")
    }

    /// Ending a session waits up to ten seconds for its cleanup. Meanwhile the page's other
    /// messages, its pings among them, must still be answered: the page gives up on a host that
    /// answers no ping for eight seconds.
    @Test func endingASessionDoesNotStallThePagesOtherMessages() async throws {
        let pair = try await Pair()
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        let ending = Task { try await ana.endSession(on: Self.phone) }
        try await Task.sleep(for: .milliseconds(300))
        let start = ContinuousClock.now
        _ = try? await ana.callTool("network_status", on: Self.phone)
        let waited = ContinuousClock.now - start
        #expect(waited < .seconds(2), "The page's next message waited \(waited) behind End Session")
        pair.runner.release()
        _ = try? await ending.value
        _ = await call.result
    }

    /// Taking a device over answers that it is still being cleaned up when the last session's call
    /// outlasts the wait. Asking again, the person gets the device once the call returns.
    @Test func takingOverAgainAfterTheCleanupWaitGetsTheDevice() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        // Ana's page looks away: her session waits, and Ben may take the phone over.
        ana.show([])
        try await eventually("an offer") { pair.ben.takeoverOffer(for: Self.phone) != nil }
        let offer = try #require(pair.ben.takeoverOffer(for: Self.phone))
        let ben = pair.ben
        let answered = Shared(false)
        let first = Task {
            defer { answered.withLock { $0 = true } }
            try await ben.takeOver(offer)
        }
        try await HostSessionsTests.eventuallyAsync("Ben to hold the phone") {
            await pair.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ben.id
        }
        // Past the wait for the cleanup, well before Ana's call has had its time.
        var waited: TimeInterval = 0
        while waited < 30, !answered.withLock({ $0 }) {
            clock.advance(by: 1)
            waited += 1
            try await Task.sleep(for: .milliseconds(50))
        }
        let refusal = await HostSessionsTests.failure { try await first.value }
        #expect(refusal?.message.contains("being cleaned up") == true, "\(refusal?.message ?? "taken over")")

        let again = Task { try await ben.takeOver(offer) }
        try await Task.sleep(for: .milliseconds(200))
        pair.runner.release()
        try await again.value
        _ = await call.result
    }

    @Test func theNextPersonWaitsForAMediaImportUnderWay() async throws {
        let pair = try await Pair()
        let gate = Shared(false)
        defer {
            gate.withLock { $0 = true }
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.startStream(deviceID: Self.phone)
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(Self.phone)) as? FakeSession)
        let importing = Shared(false)
        device.setMediaImporter { _ in
            importing.withLock { $0 = true }
            // Already copying into the device, and slow to notice it was withdrawn.
            while !gate.withLock({ $0 }) { try? await Task.sleep(for: .milliseconds(5)) }
        }
        let ana = pair.ana
        // A one-pixel PNG.
        let png = try #require(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jpNQAAAAASUVORK5CYII="))
        let upload = Task {
            try await ana.core.request {
                .mediaUploadChunk(requestId: $0, deviceId: Self.phone, fileExtension: "png", offset: 0,
                                  totalBytes: UInt32(png.count), data: png)
            }
        }
        try await eventually("the import to reach the phone") { importing.withLock { $0 } }
        let ending = Task { try await ana.endSession(on: Self.phone) }
        try await HostSessionsTests.eventuallyAsync("the phone to be cleaned up") {
            await pair.sessions.fleetInventory().unavailable[Self.phone] != nil
        }
        #expect(try await !pair.gets(pair.ben, as: Self.ben), "Ben got the phone while Ana's import still ran")
        gate.withLock { $0 = true }
        try await ending.value
        _ = await upload.result
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// A page that reloads or closes only stops waiting for its calls: one under way goes on, on
    /// a Mac with device sessions or without. Only the end of the session withdraws it.
    @Test(arguments: [false, true])
    func aCallGoesOnWhenItsPageCloses(withSessions: Bool) async throws {
        let runner: Runner
        let loop: BrowserLoopback
        let page: RemoteSession
        if withSessions {
            let pair = try await Pair()
            try await pair.hold(pair.ana, as: Self.ana)
            (runner, loop, page) = (pair.runner, pair.loop, pair.ana)
            pair.ben.close()
        } else {
            runner = Runner(movie: FileManager.default.temporaryDirectory.appending(path: "SessionHandoverTests-\(UUID().uuidString).mp4"))
            loop = try await BrowserLoopback(toolRunner: runner)
            page = try await loop.pairedSession()
        }
        defer {
            runner.release()
            loop.cleanUp()
        }
        let call = Task { try await page.callTool("clear_app_data", on: Self.phone, argumentsJSON: #"{"bundle_id":"com.example.notes"}"#) }
        try await eventually("the call to reach the phone") { runner.started("clear_app_data") }
        page.close()
        try await eventually("the Mac to see the page go") { loop.server.connectedBrowsers.isEmpty }
        runner.release()
        try await eventually("the call to finish") { runner.finished("clear_app_data") }
        _ = await call.result
    }

    @Test func aShutdownThatWaitedForAStreamStopsNoOneElsesDevice() async throws {
        let backend = SlowStartBackend()
        let pair = try await Pair(backend: backend)
        defer {
            backend.gate.continuation.finish()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana, device: "SLOW")
        let ana = pair.ana
        let stream = Task { try await ana.startStream(deviceID: "SLOW") }
        try await eventually("the stream to wait for the device") { backend.opening.withLock { $0 } }
        // The shutdown waits for the stream to start.
        let shutdown = Task { try await ana.shutdown("SLOW") }
        try await Task.sleep(for: .milliseconds(300))

        #expect(await pair.sessions.endSession(ofMember: Self.ana.id, "SLOW") == nil)
        try await pair.hold(pair.ben, as: Self.ben, device: "SLOW")
        backend.gate.continuation.finish()
        _ = await stream.result
        await #expect(throws: (any Error).self) { try await shutdown.value }
        #expect(await pair.loop.registry.devices().first { $0.id == "SLOW" }?.state == .booted, "Ana's shutdown stopped Ben's device")
    }
}

/// What outlives a session or a page for a moment, and must not reach the next one.
extension SessionHandoverTests {
    /// A capture someone at the Mac runs records the device across sessions. Ben takes the phone
    /// over while Ana's call still acts on it; what the device does meanwhile is Ana's doing, and
    /// Ben must not read it once the phone is his.
    @Test func theNextPersonCannotReadWhatThePreviousSessionsCallDidDuringTheHandover() async throws {
        let pair = try await Pair()
        defer {
            pair.runner.release()
            pair.close()
        }
        pair.runner.startCaptureOnMac(Self.phone)
        try await pair.hold(pair.ana, as: Self.ana)
        let ana = pair.ana
        let call = Task { try await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#) }
        try await eventually("the call to reach the phone") { pair.runner.started("set_location") }
        ana.show([])
        try await eventually("an offer") { pair.ben.takeoverOffer(for: Self.phone) != nil }
        let offer = try #require(pair.ben.takeoverOffer(for: Self.phone))
        let ben = pair.ben
        let taking = Task { try await ben.takeOver(offer) }
        try await HostSessionsTests.eventuallyAsync("Ben to hold the phone") {
            await pair.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ben.id
        }
        // Ana's call, still acting on the phone, signs her in somewhere.
        try await Task.sleep(for: .milliseconds(50))
        pair.runner.traffic(Self.phone, "https://example.com/login?token=ana-late")
        pair.runner.release()
        _ = await call.result
        try await taking.value
        let requests = try await ben.callTool("network_requests", on: Self.phone)
        #expect(!requests.text.contains("token=ana-late"), "Ben reads what Ana's call did after he took over: \(requests.text)")
    }

    /// A call outlives the page that sent it, so the calls of a browser's closed pages count
    /// towards its limit until they return.
    @Test func reloadingAPageDoesNotLiftTheLimitOnCallsUnderWay() async throws {
        let runner = Runner(movie: FileManager.default.temporaryDirectory.appending(path: "SessionHandoverTests-\(UUID().uuidString).mp4"))
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer {
            runner.release()
            loop.cleanUp()
        }
        let page = try await loop.pairedSession()
        let calls = (0..<RemoteToolLimits.maxConcurrentCalls).map { _ in
            Task { try await page.callTool("clear_app_data", on: Self.phone, argumentsJSON: #"{"bundle_id":"com.example.notes"}"#) }
        }
        try await eventually("the calls to reach the phone") {
            runner.startedCount("clear_app_data") == RemoteToolLimits.maxConcurrentCalls
        }
        page.close()
        try await eventually("the Mac to see the page go") { loop.server.connectedBrowsers.isEmpty }
        let reloaded = try await loop.pairedSession()
        let refusal = await HostSessionsTests.failure { _ = try await reloaded.callTool("network_status", on: Self.phone) }
        #expect(refusal?.code == .busy, "a reloaded page ran more calls than the limit: \(String(describing: refusal))")
        runner.release()
        for call in calls { _ = await call.result }
        // Once they return, the page may call again.
        try await eventually("the calls to return") { runner.startedCount("clear_app_data") == runner.finishedCount("clear_app_data") }
        try await HostSessionsTests.eventuallyAsync("the page to be let in again") {
            await HostSessionsTests.failure { _ = try await reloaded.callTool("set_location", on: Self.phone) } == nil
        }
    }

    /// Two calls at once: a status read just before the capture started, answered just after.
    /// The capture is still the session's to stop.
    @Test func aStatusReadBeforeACaptureStartedDoesNotForgetWhoseItIs() async throws {
        let runner = SlowStatusRunner()
        let capture = BrowserNetworkCapture()
        capture.allowed = true
        let session = UUID()
        func call(_ tool: String, _ argumentsJSON: String = "{}") -> RemoteToolCall {
            RemoteToolCall(clientID: "ana", clientName: "Ana", deviceID: Self.phone, tool: tool, argumentsJSON: argumentsJSON)
        }
        let requests = Task { [read = call("network_requests")] in try await capture.run(read, deviceSession: session, on: runner) }
        try await eventually("the read to see capture off") { runner.read }
        _ = try await capture.run(call("network_start"), deviceSession: session, on: runner)
        runner.answer()
        _ = try await requests.value
        #expect(capture.isCapturing(Self.phone, for: session))
    }

    /// Answers `network_requests` with the state it read when it was called, but only once told to.
    private final class SlowStatusRunner: RemoteToolRunner {
        private let state = Mutex((capturing: false, read: false, answered: false))
        var read: Bool { state.withLock { $0.read } }
        func answer() { state.withLock { $0.answered = true } }
        func tools() async -> [RemoteTool] { [] }
        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            let capturing = state.withLock { state in
                if call.tool == "network_start" { state.capturing = true }
                if call.tool == "network_requests" { state.read = true }
                return state.capturing
            }
            while call.tool == "network_requests", !state.withLock({ $0.answered }) { try await Task.sleep(for: .milliseconds(5)) }
            return RemoteToolOutput(text: #"{"capturing":\#(capturing)}"#)
        }
    }
}

/// Touch continuation and cleanup regressions around revoked and re-opened browser sessions.
extension SessionHandoverTests {
    private static let tablet = "FAKE-IPAD"

    private static func extraBrowser(
        of member: FleetMember, name: String, on loop: BrowserLoopback
    ) async throws -> RemoteSession {
        guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else {
            throw TestFailure("pairing did not open")
        }
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: name)
        return try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: loop.httpPort)!),
            connection: try RemoteClientConnection.pair(config: credentials.config, code: code),
            credentials: credentials, timeout: .seconds(10), channel: loop.webSocketChannel(origin: loop.origin)
        )
    }

    private static func bootedDevices() -> [DeviceDescriptor] {
        [
            DeviceDescriptor(
                id: DeviceID(Self.phone), name: "Fake iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3",
                modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "fake"
            ),
            DeviceDescriptor(
                id: DeviceID(Self.tablet), name: "Fake iPad", kind: .simulator, platform: .iPadOS, osVersion: "26.3",
                modelName: "iPad (A16)", modelIdentifier: "iPad15,7", state: .booted, backendID: "fake"
            ),
        ]
    }

    private static func recordedTouches(in device: FakeSession) -> [TouchPoint] {
        device.events.compactMap { event in
            switch event {
            case .touch(let phase, let location): TouchPoint(finger: 0, phase: phase, location: location)
            case .extraTouch(let point): point
            default: nil
            }
        }
    }

    private static func point(_ x: Float, _ y: Float, on device: FakeSession) -> CGPoint {
        let size = device.fakeDisplay.info.pointSize
        return CGPoint(x: Double(x) * size.width, y: Double(y) * size.height)
    }

    @Test func multiFingerTouchSequencesCompleteOnTheOriginalGrant() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let client = pair.ana.core
        let id = Self.phone
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        try await pair.hold(pair.ana, as: Self.ana)

        // Same-phase two-finger pinch, interleaved touch-screen pointers, then mixed-phase batches.
        let batches: [[RemoteTouch]] = [
            [
                RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.25),
                RemoteTouch(finger: 1, phase: .began, x: 0.75, y: 0.75),
            ],
            [
                RemoteTouch(finger: 0, phase: .moved, x: 0.375, y: 0.375),
                RemoteTouch(finger: 1, phase: .moved, x: 0.625, y: 0.625),
            ],
            [
                RemoteTouch(finger: 0, phase: .ended, x: 0.375, y: 0.375),
                RemoteTouch(finger: 1, phase: .ended, x: 0.625, y: 0.625),
            ],
            [RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.5)],
            [RemoteTouch(finger: 1, phase: .began, x: 0.75, y: 0.5)],
            [RemoteTouch(finger: 0, phase: .moved, x: 0.375, y: 0.5)],
            [RemoteTouch(finger: 1, phase: .ended, x: 0.75, y: 0.5)],
            [RemoteTouch(finger: 0, phase: .ended, x: 0.375, y: 0.5)],
            [RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)],
            [
                RemoteTouch(finger: 0, phase: .moved, x: 0.375, y: 0.75),
                RemoteTouch(finger: 1, phase: .began, x: 0.625, y: 0.25),
            ],
            [
                RemoteTouch(finger: 0, phase: .ended, x: 0.375, y: 0.75),
                RemoteTouch(finger: 1, phase: .moved, x: 0.5, y: 0.25),
            ],
            [RemoteTouch(finger: 1, phase: .ended, x: 0.5, y: 0.25)],
        ]
        for batch in batches {
            client.send(.touches(deviceId: id, touches: batch))
        }
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }

        let expected: [TouchPoint] = batches.flatMap { batch in
            batch.map { touch in
                let phase: TouchPhase = switch touch.phase {
                case .began: .began
                case .moved: .moved
                case .ended: .ended
                case .cancelled: .cancelled
                }
                return TouchPoint(finger: Int(touch.finger), phase: phase, location: Self.point(touch.x, touch.y, on: device))
            }
        }
        #expect(Self.recordedTouches(in: device) == expected)
        #expect(await pair.sessions.state(of: id)?.holder.person?.memberID == Self.ana.id)
    }

    @Test func aMultiFingerLiftIsRejectedAfterRemoteEndAndAcrossAReopenedGrant() async throws {
        let pair = try await Pair()
        let second = try await Self.extraBrowser(of: Self.ana, name: "Ana's Second Browser", on: pair.loop)
        defer {
            second.close()
            pair.close()
        }
        let client = pair.ana.core
        let id = Self.phone
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        try await pair.hold(pair.ana, as: Self.ana)
        let stream = try await pair.ana.startStream(deviceID: id)

        let down = [
            RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.25),
            RemoteTouch(finger: 1, phase: .began, x: 0.75, y: 0.75),
        ]
        let stalePairCancel = [
            RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.25),
            RemoteTouch(finger: 1, phase: .cancelled, x: 0.75, y: 0.75),
        ]
        let staleExtraCancel = [RemoteTouch(finger: 1, phase: .cancelled, x: 0.75, y: 0.75)]
        client.send(.touches(deviceId: id, touches: down))
        try await eventually("both fingers to reach the phone") { Self.recordedTouches(in: device).count == 2 }
        let initialTouches = Self.recordedTouches(in: device)

        // End from the person's other connection, matching the two-tab Canvas teardown sequence.
        try await second.endSession(on: id)
        try #require(await pair.sessions.state(of: id) == nil)
        try await eventually("Ana's stream to end after remote End") { stream.isEnded }

        client.send(.touches(deviceId: id, touches: stalePairCancel))
        client.send(.touches(deviceId: id, touches: staleExtraCancel))
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id) == nil)
        #expect(Self.recordedTouches(in: device) == initialTouches)

        try await pair.hold(pair.ana, as: Self.ana)
        client.send(.touches(deviceId: id, touches: stalePairCancel))
        client.send(.touches(deviceId: id, touches: staleExtraCancel))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }
        #expect(Self.recordedTouches(in: device) == initialTouches)

        // Fresh multi-finger input on the re-opened grant must still work end to end.
        let freshDown = [
            RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5),
            RemoteTouch(finger: 1, phase: .began, x: 0.75, y: 0.5),
        ]
        let freshMove = [
            RemoteTouch(finger: 0, phase: .moved, x: 0.5, y: 0.375),
            RemoteTouch(finger: 1, phase: .moved, x: 0.75, y: 0.375),
        ]
        let freshUp = [
            RemoteTouch(finger: 0, phase: .ended, x: 0.5, y: 0.375),
            RemoteTouch(finger: 1, phase: .ended, x: 0.75, y: 0.375),
        ]
        client.send(.touches(deviceId: id, touches: freshDown))
        client.send(.touches(deviceId: id, touches: freshMove))
        client.send(.touches(deviceId: id, touches: freshUp))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }

        #expect(Self.recordedTouches(in: device) == initialTouches + [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.5, 0.5, on: device)),
            TouchPoint(finger: 1, phase: .began, location: Self.point(0.75, 0.5, on: device)),
            TouchPoint(finger: 0, phase: .moved, location: Self.point(0.5, 0.375, on: device)),
            TouchPoint(finger: 1, phase: .moved, location: Self.point(0.75, 0.375, on: device)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.5, 0.375, on: device)),
            TouchPoint(finger: 1, phase: .ended, location: Self.point(0.75, 0.375, on: device)),
        ])
    }

    @Test func aMixedStaleContinuationCannotClaimOrCrossIntoANewGrant() async throws {
        let pair = try await Pair()
        let second = try await Self.extraBrowser(of: Self.ana, name: "Ana's Second Browser", on: pair.loop)
        defer {
            second.close()
            pair.close()
        }
        let client = pair.ana.core
        let id = Self.phone
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        try await pair.hold(pair.ana, as: Self.ana)

        client.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)]))
        try await eventually("the initial finger to reach the phone") { Self.recordedTouches(in: device).count == 1 }
        let initialTouches = Self.recordedTouches(in: device)

        try await second.endSession(on: id)
        try #require(await pair.sessions.state(of: id) == nil)

        let staleMixedMove = [
            RemoteTouch(finger: 0, phase: .moved, x: 0.375, y: 0.75),
            RemoteTouch(finger: 1, phase: .began, x: 0.625, y: 0.25),
        ]
        let staleMixedCancel = [
            RemoteTouch(finger: 0, phase: .cancelled, x: 0.375, y: 0.75),
            RemoteTouch(finger: 1, phase: .began, x: 0.625, y: 0.25),
        ]
        client.send(.touches(deviceId: id, touches: staleMixedMove))
        client.send(.touches(deviceId: id, touches: staleMixedCancel))
        _ = try await client.request { .listTools(requestId: $0) }
        #expect(await pair.sessions.state(of: id) == nil)
        #expect(Self.recordedTouches(in: device) == initialTouches)

        // Even after Ana re-opens the device, a mixed batch before a fresh began-only touch is rejected.
        try await pair.hold(pair.ana, as: Self.ana)
        client.send(.touches(deviceId: id, touches: staleMixedMove))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }
        #expect(Self.recordedTouches(in: device) == initialTouches)

        // A fresh began-only touch establishes the new grant, after which mixed batches work again.
        client.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5)]))
        client.send(.touches(deviceId: id, touches: [
            RemoteTouch(finger: 0, phase: .moved, x: 0.625, y: 0.5),
            RemoteTouch(finger: 1, phase: .began, x: 0.25, y: 0.25),
        ]))
        client.send(.touches(deviceId: id, touches: [
            RemoteTouch(finger: 0, phase: .ended, x: 0.625, y: 0.5),
            RemoteTouch(finger: 1, phase: .ended, x: 0.25, y: 0.25),
        ]))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: id) }

        #expect(Self.recordedTouches(in: device) == initialTouches + [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.5, 0.5, on: device)),
            TouchPoint(finger: 0, phase: .moved, location: Self.point(0.625, 0.5, on: device)),
            TouchPoint(finger: 1, phase: .began, location: Self.point(0.25, 0.25, on: device)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.625, 0.5, on: device)),
            TouchPoint(finger: 1, phase: .ended, location: Self.point(0.25, 0.25, on: device)),
        ])
    }

    @Test func aStaleLiftFromTheEndedConnectionCannotCancelTheOtherConnectionsNewTouch() async throws {
        let pair = try await Pair()
        let second = try await Self.extraBrowser(of: Self.ana, name: "Ana's Second Browser", on: pair.loop)
        defer {
            second.close()
            pair.close()
        }
        let id = Self.phone
        let device = try #require(try await pair.loop.registry.session(for: DeviceID(id)) as? FakeSession)
        try await pair.hold(pair.ana, as: Self.ana)

        pair.ana.core.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)]))
        try await eventually("Ana's first touch to reach the phone") { Self.recordedTouches(in: device).count == 1 }

        try await second.endSession(on: id)
        try #require(await pair.sessions.state(of: id) == nil)
        try await pair.hold(second, as: Self.ana)

        second.core.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5)]))
        try await eventually("Ana's second connection touch to reach the phone") { Self.recordedTouches(in: device).count == 2 }

        // The first connection's late cancel must not reach the new grant even though it still lists the device.
        pair.ana.core.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.75)]))
        let fence = try await pair.ana.core.request { .screenshot(requestId: $0, deviceId: id) }
        guard case .screenshot = fence else { throw TestFailure("expected screenshot fence on the active grant") }

        second.core.send(.touches(deviceId: id, touches: [RemoteTouch(finger: 0, phase: .ended, x: 0.5, y: 0.5)]))
        _ = try await second.core.request { .screenshot(requestId: $0, deviceId: id) }

        #expect(Self.recordedTouches(in: device) == [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.25, 0.75, on: device)),
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.5, 0.5, on: device)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.5, 0.5, on: device)),
        ])
    }

    @Test func remoteEndDropsOnlyTheEndedDeviceAndPreservesIndependentTouchInput() async throws {
        let pair = try await Pair(backend: FakeBackend(devices: Self.bootedDevices()))
        let second = try await Self.extraBrowser(of: Self.ana, name: "Ana's Second Browser", on: pair.loop)
        defer {
            second.close()
            pair.close()
        }
        let client = pair.ana.core
        let phoneID = Self.phone
        let tabletID = Self.tablet
        let phoneDevice = try #require(try await pair.loop.registry.session(for: DeviceID(phoneID)) as? FakeSession)
        let tabletDevice = try #require(try await pair.loop.registry.session(for: DeviceID(tabletID)) as? FakeSession)

        pair.ana.show([phoneID, tabletID])
        try await HostSessionsTests.eventuallyAsync("Ana to hold both devices") {
            let phone = await pair.sessions.state(of: phoneID)
            let tablet = await pair.sessions.state(of: tabletID)
            return phone?.holder.person?.memberID == Self.ana.id && tablet?.holder.person?.memberID == Self.ana.id
        }
        let phoneStream = try await pair.ana.startStream(deviceID: phoneID)
        let tabletStream = try await pair.ana.startStream(deviceID: tabletID)

        client.send(.touches(deviceId: phoneID, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)]))
        client.send(.touches(deviceId: tabletID, touches: [
            RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.25),
            RemoteTouch(finger: 1, phase: .began, x: 0.75, y: 0.75),
        ]))
        try await eventually("both devices to receive initial touches") {
            Self.recordedTouches(in: phoneDevice).count == 1 && Self.recordedTouches(in: tabletDevice).count == 2
        }
        let initialPhone = Self.recordedTouches(in: phoneDevice)

        try await second.endSession(on: phoneID)
        try #require(await pair.sessions.state(of: phoneID) == nil)
        try await eventually("Ana's phone stream to end") { phoneStream.isEnded }
        #expect(await pair.sessions.state(of: tabletID)?.holder.person?.memberID == Self.ana.id)
        #expect(!tabletStream.isEnded)

        // Ending the phone must block its stale cancel while the tablet finishes its own multi-finger gesture.
        client.send(.touches(deviceId: phoneID, touches: [RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.75)]))
        client.send(.touches(deviceId: tabletID, touches: [
            RemoteTouch(finger: 0, phase: .moved, x: 0.375, y: 0.375),
            RemoteTouch(finger: 1, phase: .moved, x: 0.625, y: 0.625),
        ]))
        client.send(.touches(deviceId: tabletID, touches: [
            RemoteTouch(finger: 0, phase: .ended, x: 0.375, y: 0.375),
            RemoteTouch(finger: 1, phase: .ended, x: 0.625, y: 0.625),
        ]))
        _ = try await client.request { .listTools(requestId: $0) }
        _ = try await client.request { .screenshot(requestId: $0, deviceId: tabletID) }

        #expect(await pair.sessions.state(of: phoneID) == nil)
        #expect(Self.recordedTouches(in: phoneDevice) == initialPhone)
        #expect(await pair.sessions.state(of: tabletID)?.holder.person?.memberID == Self.ana.id)
        #expect(!tabletStream.isEnded)
        let tabletAfterHandover: [TouchPoint] = [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.25, 0.25, on: tabletDevice)),
            TouchPoint(finger: 1, phase: .began, location: Self.point(0.75, 0.75, on: tabletDevice)),
            TouchPoint(finger: 0, phase: .moved, location: Self.point(0.375, 0.375, on: tabletDevice)),
            TouchPoint(finger: 1, phase: .moved, location: Self.point(0.625, 0.625, on: tabletDevice)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.375, 0.375, on: tabletDevice)),
            TouchPoint(finger: 1, phase: .ended, location: Self.point(0.625, 0.625, on: tabletDevice)),
        ]
        #expect(Self.recordedTouches(in: tabletDevice) == tabletAfterHandover)

        // Re-open only the phone while keeping the tablet selected; stale cancel stays blocked and both accept fresh input.
        pair.ana.show([tabletID])
        pair.ana.show([phoneID, tabletID])
        try await HostSessionsTests.eventuallyAsync("Ana to re-open the phone") {
            await pair.sessions.state(of: phoneID)?.holder.person?.memberID == Self.ana.id
        }
        client.send(.touches(deviceId: phoneID, touches: [RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.75)]))
        client.send(.touches(deviceId: phoneID, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5)]))
        client.send(.touches(deviceId: phoneID, touches: [RemoteTouch(finger: 0, phase: .ended, x: 0.5, y: 0.5)]))
        client.send(.touches(deviceId: tabletID, touches: [RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5)]))
        client.send(.touches(deviceId: tabletID, touches: [RemoteTouch(finger: 0, phase: .ended, x: 0.5, y: 0.5)]))
        _ = try await client.request { .screenshot(requestId: $0, deviceId: phoneID) }
        _ = try await client.request { .screenshot(requestId: $0, deviceId: tabletID) }

        #expect(Self.recordedTouches(in: phoneDevice) == initialPhone + [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.5, 0.5, on: phoneDevice)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.5, 0.5, on: phoneDevice)),
        ])
        #expect(Self.recordedTouches(in: tabletDevice) == tabletAfterHandover + [
            TouchPoint(finger: 0, phase: .began, location: Self.point(0.5, 0.5, on: tabletDevice)),
            TouchPoint(finger: 0, phase: .ended, location: Self.point(0.5, 0.5, on: tabletDevice)),
        ])
        #expect(!tabletStream.isEnded)
    }
}
