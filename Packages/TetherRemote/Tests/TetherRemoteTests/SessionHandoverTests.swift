import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private extension DeviceSessions {
    func finishedBrowserCleanups(on device: String) -> Bool {
        drains[device] == nil && failedCleanups[device] == nil
    }

    func hasRouteRetry(on device: String, at deadline: Date) -> Bool {
        guard let failed = failedCleanups[device] else { return false }
        return drains[device] == nil && failed.timer != nil && failed.timerDeadline == deadline
            && lateWork[device]?.timer != nil
    }

    func hasHeldNetworkCleanup(on device: String) -> Bool {
        holds[device]?.work.cleanups["network"] != nil
    }
}

/// What one person started on a device must end with their session, before the next person gets
/// the device: a picture of it, a recording, a network capture and a tool call under way.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct SessionHandoverTests {
    private static let phone = "FAKE-IPHONE"
    private static let ana = FleetMember(id: "member-a", name: "Ana")
    private static let ben = FleetMember(id: "member-b", name: "Ben")

    /// Zero-CPU, cancellation-proof gate with a bounded safety timeout so tests can never spin or
    /// hold the shared build lock indefinitely.
    private final class StopGate: Sendable {
        private let state = Mutex<(opened: Bool, waiters: [CheckedContinuation<Void, Never>])>((false, []))

        func open() {
            let waiters = state.withLock { state -> [CheckedContinuation<Void, Never>] in
                state.opened = true
                let pending = state.waiters
                state.waiters.removeAll()
                return pending
            }
            for waiter in waiters { waiter.resume() }
        }

        var isWaiting: Bool { state.withLock { !$0.waiters.isEmpty } }

        func wait(atMost limit: Duration = .seconds(20)) async {
            let safety = Task.detached { [weak self] in
                try? await Task.sleep(for: limit)
                self?.open()
            }
            defer { safety.cancel() }
            await withCheckedContinuation { continuation in
                let alreadyOpen = state.withLock { state -> Bool in
                    if state.opened { return true }
                    state.waiters.append(continuation)
                    return false
                }
                if alreadyOpen { continuation.resume() }
            }
        }
    }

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
            /// Which capture runs on each device, a new number each time one starts.
            var captureIDs: [String: UInt64] = [:]
            var captures: UInt64 = 0
            var routeResetPending = false
            var replaceBeforeReset = false
            var failedResets = 0
            var setupFailureLeavesRoutePending: Bool?
            var failNextStatus = false
            var omitRouteStatus = false
            var loseStopReply = false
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
            /// The next stop of a capture or its route waits, deaf to cancellation, until
            /// `release()`, then fails or succeeds.
            var hangStop: Bool?
            var hangQueue: [(fails: Bool, gate: StopGate)] = []
            var startQueue: [(fails: Bool, report: Bool, gate: StopGate, afterReceiptGate: StopGate?)] = []
            var captureClients: Set<String> = []
            var replyGates: [String: StopGate] = [:]
            var pausedReplies: Set<String> = []
            var confirmedCaptureStarts = 0
            var cancelAwareStatus = false
            var activeStops = 0
            var maxActiveStops = 0
            var automaticStopsStarted = 0
            var activeAutomaticStops = 0
            var maxActiveAutomaticStops = 0
            var automaticNetworkCleanups: [RemoteToolCall.NetworkCleanup] = []
        }

        private let state = Mutex(State())
        private let releaseGate = StopGate()
        private let movie: URL

        /// Movies are written next to `movie`, numbered.
        init(movie: URL) { self.movie = movie }

        func recording(_ device: String) -> Bool { state.withLock { $0.recording[device] != nil } }
        func capturing(_ device: String) -> Bool { state.withLock { $0.capturing.contains(device) } }
        func captureID(on device: String) -> UInt64? { state.withLock { $0.captureIDs[device] } }
        func started(_ tool: String) -> Bool { state.withLock { $0.started.contains(tool) } }
        func startedCount(_ tool: String) -> Int { state.withLock { $0.started.filter { $0 == tool }.count } }
        func finishedCount(_ tool: String) -> Int { state.withLock { $0.finished.filter { $0 == tool }.count } }
        func finished(_ tool: String) -> Bool { state.withLock { $0.finished.contains(tool) } }
        func release() {
            state.withLock { $0.released = true }
            releaseGate.open()
        }
        func hangNextStop(fails: Bool = true) { state.withLock { $0.hangStop = fails } }
        fileprivate func enqueueStopHang(fails: Bool) -> StopGate {
            let gate = StopGate()
            state.withLock { $0.hangQueue.append((fails, gate)) }
            return gate
        }
        fileprivate func enqueueStartHang(
            fails: Bool, report: Bool = false, afterReceiptGate: StopGate? = nil
        ) -> StopGate {
            let gate = StopGate()
            state.withLock { $0.startQueue.append((fails, report, gate, afterReceiptGate)) }
            return gate
        }
        var confirmedCaptureStartCount: Int { state.withLock { $0.confirmedCaptureStarts } }
        var captureClients: Set<String> { state.withLock { $0.captureClients } }

        /// The proxy has already acted. Only delivery of the original result waits.
        func delayReply(to tool: String) -> StopGate {
            let gate = StopGate()
            state.withLock { $0.replyGates[tool] = gate }
            return gate
        }

        func pausedReply(to tool: String) -> Bool { state.withLock { $0.pausedReplies.contains(tool) } }

        private func deliver(_ output: RemoteToolOutput, for tool: String) async -> RemoteToolOutput {
            let gate = state.withLock { state -> StopGate? in
                guard let gate = state.replyGates.removeValue(forKey: tool) else { return nil }
                state.pausedReplies.insert(tool)
                return gate
            }
            if let gate {
                await gate.wait()
                state.withLock { _ = $0.pausedReplies.remove(tool) }
            }
            return output
        }
        func setCancelAwareStatus(_ enabled: Bool) { state.withLock { $0.cancelAwareStatus = enabled } }
        var maxConcurrentStops: Int { state.withLock { $0.maxActiveStops } }
        var startedAutomaticStopCount: Int { state.withLock { $0.automaticStopsStarted } }
        var maxConcurrentAutomaticStops: Int { state.withLock { $0.maxActiveAutomaticStops } }
        var hasActiveAutomaticStop: Bool { state.withLock { $0.activeAutomaticStops > 0 } }
        var automaticNetworkCleanups: [RemoteToolCall.NetworkCleanup] { state.withLock { $0.automaticNetworkCleanups } }
        func failStopWhenNotRecording() { state.withLock { $0.strictStop = true } }
        func failAfterStarting() { state.withLock { $0.startsThenFails = true } }
        func failResets(_ count: Int, whileStarting: Bool = false) {
            state.withLock {
                $0.failedResets = count
                $0.setupFailureLeavesRoutePending = whileStarting ? true : nil
            }
        }
        func failSetupAfterRestoringRoute() { state.withLock { $0.setupFailureLeavesRoutePending = false } }
        func omitRouteStatus(_ omit: Bool) { state.withLock { $0.omitRouteStatus = omit } }
        var routeResetPending: Bool { state.withLock { $0.routeResetPending } }
        func replaceBeforeReset() { state.withLock { $0.replaceBeforeReset = true } }
        func loseStopReply() { state.withLock { $0.loseStopReply = true } }
        func failNextStatus() { state.withLock { $0.failNextStatus = true } }
        /// Someone at the Mac, or an agent, stops the recording, past the browser.
        func stopRecordingOnMac(_ device: String) { state.withLock { _ = $0.recording.removeValue(forKey: device) } }
        /// Someone at the Mac, or an agent, starts a recording, past the browser.
        func startRecordingOnMac(_ device: String) { record(device) }
        /// Someone at the Mac starts a capture, past the browser.
        func startCaptureOnMac(_ device: String) {
            state.withLock {
                $0.routeResetPending = false
                _ = Self.beginCapture(on: device, &$0)
            }
        }
        /// Someone at the Mac stops the capture, past the browser.
        func stopCaptureOnMac(_ device: String) {
            state.withLock {
                $0.capturing.remove(device)
                $0.captureIDs[device] = nil
            }
        }

        private static func beginCapture(on device: String, _ state: inout State) -> UInt64 {
            state.captures += 1
            state.capturing.insert(device)
            state.captureIDs[device] = state.captures
            return state.captures
        }

        private func hangIfAsked() async throws -> Bool {
            if let next = state.withLock({ state -> (fails: Bool, gate: StopGate)? in
                state.hangQueue.isEmpty ? nil : state.hangQueue.removeFirst()
            }) {
                await next.gate.wait()
                if next.fails { throw RemoteToolRefusal("network_stop took too long.") }
                return true
            }
            guard let fails = state.withLock({ state -> Bool? in
                defer { state.hangStop = nil }
                return state.hangStop
            }) else { return false }
            await releaseGate.wait()
            if fails { throw RemoteToolRefusal("network_stop took too long.") }
            return true
        }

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
                "read_logs", "list_crash_reports", "read_crash_report", RemoteToolLimits.passcodeKeypad,
            ].map { RemoteTool(name: $0, title: $0) }
        }

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            state.withLock { $0.started.append(call.tool) }
            switch call.tool {
            case RemoteToolLimits.passcodeKeypad:
                // As the Touch ID prompt does: it stays until someone answers or the call ends.
                do { try await Task.sleep(for: .seconds(60)) } catch {
                    state.withLock { $0.finished.append(call.tool) }
                    throw error
                }
                return RemoteToolOutput(text: "{}")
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
                if state.withLock({ $0.cancelAwareStatus }) {
                    try Task.checkCancellation()
                }
                if state.withLock({ state in
                    defer { state.failNextStatus = false }
                    return state.failNextStatus
                }) { throw RemoteToolRefusal("No status reply.") }
                let (capturing, captureID, pending) = state.withLock { state -> (Bool, UInt64?, Bool?) in
                    return (state.capturing.contains(call.deviceID), state.captureIDs[call.deviceID],
                            state.omitRouteStatus ? nil : state.routeResetPending)
                }
                let text = pending.map { #"{"capturing":\#(capturing),"routeResetPending":\#($0)}"# }
                    ?? #"{"capturing":\#(capturing)}"#
                let result = RemoteToolOutput(text: text, captureID: capturing ? captureID : nil)
                return await deliver(result, for: call.tool)
            case "network_start":
                let pendingStart = state.withLock {
                    state -> (fails: Bool, report: Bool, gate: StopGate, afterReceiptGate: StopGate?)? in
                    state.captureClients.insert(call.clientID)
                    return state.startQueue.isEmpty ? nil : state.startQueue.removeFirst()
                }
                if let pendingStart {
                    await pendingStart.gate.wait()
                }
                if state.withLock({ state in
                    guard let pending = state.setupFailureLeavesRoutePending else { return false }
                    state.routeResetPending = pending
                    return true
                }) {
                    if pendingStart?.report == true { call.startReceipt?.confirm(movie: nil, captureID: nil) }
                    return await deliver(RemoteToolOutput(text: "Proxy setup failed.", isError: true), for: call.tool)
                }
                let id = state.withLock { state -> UInt64 in
                    state.routeResetPending = false
                    return Self.beginCapture(on: call.deviceID, &state)
                }
                if pendingStart?.report == true {
                    call.startReceipt?.confirm(movie: nil, captureID: id)
                    state.withLock { $0.confirmedCaptureStarts += 1 }
                }
                if let afterReceiptGate = pendingStart?.afterReceiptGate {
                    await afterReceiptGate.wait()
                }
                if let pendingStart, pendingStart.fails {
                    throw RemoteToolRefusal("network_start took too long.")
                }
                if state.withLock({ $0.startsThenFails }) { throw RemoteToolRefusal("network_start took too long.") }
                return RemoteToolOutput(text: "Started.", captureID: id)
            case "network_stop":
                let isAutomatic = call.networkCleanup != nil
                state.withLock { state in
                    state.activeStops += 1
                    state.maxActiveStops = max(state.maxActiveStops, state.activeStops)
                    if let cleanup = call.networkCleanup {
                        state.automaticStopsStarted += 1
                        state.activeAutomaticStops += 1
                        state.maxActiveAutomaticStops = max(state.maxActiveAutomaticStops, state.activeAutomaticStops)
                        state.automaticNetworkCleanups.append(cleanup)
                    }
                }
                defer {
                    state.withLock { state in
                        state.activeStops -= 1
                        if isAutomatic { state.activeAutomaticStops -= 1 }
                    }
                }
                _ = try await hangIfAsked()
                // As the Mac's capture service does: the capture stops even when the device's
                // network settings cannot be put back, and the stop then fails.
                let erased = state.withLock { state in
                    if state.replaceBeforeReset {
                        state.replaceBeforeReset = false
                        _ = Self.beginCapture(on: call.deviceID, &state)
                        state.routeResetPending = false
                    }
                    if state.capturing.contains(call.deviceID) {
                        switch call.networkCleanup {
                        case .routeReset: return false
                        case .capture(let expected?) where expected != state.captureIDs[call.deviceID]: return false
                        default: break
                        }
                    }
                    state.capturing.remove(call.deviceID)
                    state.captureIDs[call.deviceID] = nil
                    state.routeResetPending = state.failedResets > 0
                    if state.routeResetPending { state.failedResets -= 1 }
                    return state.erased.contains(call.deviceID)
                }
                if routeResetPending { throw RemoteToolRefusal("The proxy setting could not be restored.") }
                if erased { throw RemoteToolRefusal("Test iPhone is not running.") }
                let lostReply = !isAutomatic && state.withLock { $0.loseStopReply }
                let output = await deliver(RemoteToolOutput(text: "Stopped."), for: call.tool)
                if lostReply { throw CancellationError() }
                return output
            case "read_logs", "list_crash_reports", "read_crash_report":
                guard let start = call.sessionSince else { throw RemoteToolRefusal("Missing session start") }
                return RemoteToolOutput(text: String(start.timeIntervalSince1970))
            case "network_requests":
                if call.argumentsJSON.contains("json") {
                    let (capturing, captureID, pending) = state.withLock { state -> (Bool, UInt64?, Bool?) in
                        (state.capturing.contains(call.deviceID), state.captureIDs[call.deviceID],
                         state.omitRouteStatus ? nil : state.routeResetPending)
                    }
                    let text = pending.map { #"{"capturing":\#(capturing),"routeResetPending":\#($0),"requests":[]}"# }
                        ?? #"{"capturing":\#(capturing),"requests":[]}"#
                    let result = RemoteToolOutput(text: text, captureID: capturing ? captureID : nil)
                    return await deliver(result, for: call.tool)
                }
                // As the core does: a caller with a session sees what was recorded since it began.
                let requests = state.withLock { $0.requests[call.deviceID, default: []] }
                    .filter { request in call.sessionSince.map { request.at > $0 } ?? true }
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
                await releaseGate.wait()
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

        static func browser(of member: FleetMember, on loop: BrowserLoopback) async throws -> RemoteSession {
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

    /// Draws on the phone until every counter in `counters` has risen, failing after five seconds.
    private static func drawUntilFrames(_ fleet: HostSessionsTests.Fleet, _ counters: [Shared<Int>]) async throws {
        let display = try fleet.loop.session().fakeDisplay
        let before = counters.map { counter in counter.withLock { $0 } }
        var step = 0
        try await eventually("frames of the phone") {
            display.render(touch: CGPoint(x: 20 + step % 20 * 5, y: 60))
            step += 1
            return zip(counters, before).allSatisfy { counter, count in counter.withLock { $0 } > count }
        }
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
        try await Self.drawUntilFrames(fleet, [frames, others])

        let offer = try #require(ana.takeoverOffer(for: Self.phone))
        try await ana.takeOver(offer)
        #expect(await fleet.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ana.id)
        try await eventually("both spectator streams to end") { mine.isEnded && other.isEnded }
        #expect(await HostSessionsTests.failure { _ = try await ben.startStream(deviceID: Self.phone) }?.code == .busy)

        let fresh = try await ana.startStream(deviceID: Self.phone)
        let (picture, watching) = Self.count(fresh)
        defer { watching.cancel() }
        try await Self.drawUntilFrames(fleet, [picture])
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
        // Ana watches the agent.
        try await Self.drawUntilFrames(fleet, [frames])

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
        try await Self.drawUntilFrames(fleet, [frames])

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
        try await Self.drawUntilFrames(fleet, [frames])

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

    private func assertWaitingForCleanup(_ pair: Pair) async {
        let before = pair.runner.startedCount("network_status")
        let refusal = await HostSessionsTests.failure {
            _ = try await pair.ben.callTool("network_status", on: Self.phone)
        }
        #expect(refusal?.code == .busy)
        #expect(pair.runner.startedCount("network_status") == before)
    }

    @Test(arguments: [false, true], [false, true])
    func twoPairingsKeepTheirSessionsLastCapture(withdraw: Bool, macReplacement: Bool) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let desktop = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { desktop.close() }
        let runner = pair.runner
        let laptop = pair.ana
        try await pair.hold(laptop, as: Self.ana)
        let held = try #require(await pair.sessions.state(of: Self.phone)?.sessionID)
        let seen = HostSessionsTests.Sessions(desktop)
        desktop.show([Self.phone])
        try await eventually("the second pairing to see the same member's hold") {
            seen.holder(of: Self.phone) == .you
        }

        // The desktop took its first status reading before the laptop started.
        let reply = StopGate()
        let dispatch = runner.enqueueStartHang(fails: false, report: true, afterReceiptGate: reply)
        let delayed = Task { try? await desktop.callTool("network_start", on: Self.phone) }
        defer { dispatch.open(); reply.open(); delayed.cancel() }
        try await eventually("the desktop start to wait at the proxy") { runner.startedCount("network_start") == 1 }
        let first = try await laptop.callTool("network_start", on: Self.phone)
        try #require(!first.isError)
        try #require(runner.captureClients.count == 2)
        #expect(await pair.sessions.state(of: Self.phone)?.sessionID == held)
        runner.stopCaptureOnMac(Self.phone)
        dispatch.open()
        try await eventually("the desktop receipt before its reply") { runner.confirmedCaptureStartCount == 1 }
        if macReplacement {
            runner.stopCaptureOnMac(Self.phone)
            runner.startCaptureOnMac(Self.phone)
        }
        let stop = runner.enqueueStopHang(fails: false)
        defer { stop.open() }
        runner.failNextStatus()
        let ending = Task {
            if !withdraw { _ = await delayed.value }
            try await laptop.endSession(on: Self.phone)
        }
        defer { ending.cancel() }
        if withdraw {
            try await HostSessionsTests.eventuallyAsync("the end to withdraw the outstanding call") {
                await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
            }
        }
        reply.open()
        let result = await delayed.value
        if !withdraw { #expect(result?.isError == false) }
        if !macReplacement {
            try await eventually("an exact stop for the other pairing's live capture") {
                runner.startedAutomaticStopCount == 1
            }
            #expect(runner.automaticNetworkCleanups == [.capture(2)])
            await assertWaitingForCleanup(pair)
        }
        stop.open()
        try await ending.value
        try await pair.hold(pair.ben, as: Self.ben)
        #expect(runner.capturing(Self.phone) == macReplacement)
        #expect(runner.automaticNetworkCleanups == (macReplacement ? [] : [.capture(2)]))
    }

    @Test(arguments: ["network_stop", "network_status"])
    func aLateReplyCannotClearANewerRouteReset(_ oldTool: String) async throws {
        let pair = try await Pair(clock: ManualSessionClock())
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let dispatch = runner.enqueueStartHang(fails: false, report: true)
        let newStart = Task { try await ana.callTool("network_start", on: Self.phone) }
        defer { dispatch.open(); newStart.cancel() }
        try await eventually("the overlapping start to reach the proxy") { runner.startedCount("network_start") == 1 }
        let first = try await ana.callTool("network_start", on: Self.phone)
        try #require(!first.isError)
        if oldTool == "network_status" { runner.stopCaptureOnMac(Self.phone) }
        let gate = runner.delayReply(to: oldTool)
        let earlier = Task { try await ana.callTool(oldTool, on: Self.phone) }
        defer { gate.open(); earlier.cancel() }
        try await eventually("the original proxy reply to wait in transit") { runner.pausedReply(to: oldTool) }
        try #require(!runner.capturing(Self.phone))
        try #require(!runner.routeResetPending)

        runner.failResets(1, whileStarting: true)
        dispatch.open()
        let failed = try await newStart.value
        try #require(failed.isError)
        try #require(runner.routeResetPending)
        gate.open()
        let oldResult = try await earlier.value
        try #require(!oldResult.isError)

        let stop = runner.enqueueStopHang(fails: false)
        let ending = Task { try await ana.endSession(on: Self.phone) }
        defer { stop.open(); ending.cancel() }
        try await eventually("the next holder to wait for the newer route") { runner.startedAutomaticStopCount == 1 }
        #expect(runner.automaticNetworkCleanups == [.routeReset])
        await assertWaitingForCleanup(pair)
        stop.open()
        try await ending.value
        #expect(runner.routeResetPending)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        await assertWaitingForCleanup(pair)
        await pair.sessions.retryFailedCleanups(of: Self.phone)
        await pair.sessions.finishCleanup(Self.phone)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset])
        #expect(!runner.routeResetPending)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test(arguments: [false, true], [false, true])
    func anOlderStopReplyCannotLoseALaterFailedReset(losesStatus: Bool, macReplacement: Bool) async throws {
        let pair = try await Pair(clock: ManualSessionClock())
        defer { pair.close() }
        let secondTab = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { secondTab.close() }
        let runner = pair.runner
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let started = try await ana.callTool("network_start", on: Self.phone)
        try #require(!started.isError)
        try #require(runner.captureID(on: Self.phone) == 1)

        let reply = runner.delayReply(to: "network_stop")
        let earlier = Task { try await ana.callTool("network_stop", on: Self.phone) }
        defer {
            reply.open()
            earlier.cancel()
        }
        try await eventually("the first stop to succeed before its reply") { runner.pausedReply(to: "network_stop") }
        try #require(!runner.capturing(Self.phone) && !runner.routeResetPending)
        runner.startCaptureOnMac(Self.phone)
        let dispatch = runner.enqueueStopHang(fails: false)
        let later = Task {
            await HostSessionsTests.failure { _ = try await secondTab.callTool("network_stop", on: Self.phone) }
        }
        defer {
            dispatch.open()
            later.cancel()
        }
        // The second stop has read the browser's old owner and is waiting before touching the proxy.
        try await eventually("the second stop to reach its gate") { runner.startedCount("network_stop") == 2 }
        reply.open()
        let stopped = try await earlier.value
        try #require(!stopped.isError && runner.captureID(on: Self.phone) == 2)

        let statusReads = runner.startedCount("network_status")
        runner.failResets(2)
        if losesStatus { runner.failNextStatus() }
        dispatch.open()
        let refused = await later.value
        try #require(refused?.message == "The proxy setting could not be restored.")
        try #require(!runner.capturing(Self.phone) && runner.routeResetPending)
        #expect(runner.startedCount("network_status") == statusReads + 1)

        if macReplacement {
            runner.startCaptureOnMac(Self.phone)
            try await ana.endSession(on: Self.phone)
            try await pair.hold(pair.ben, as: Self.ben)
            #expect(runner.captureID(on: Self.phone) == 3)
            #expect(runner.automaticNetworkCleanups.isEmpty)
            return
        }

        let reset = runner.enqueueStopHang(fails: false)
        let ended = Shared(false)
        let ending = Task {
            defer { ended.withLock { $0 = true } }
            try await ana.endSession(on: Self.phone)
        }
        defer {
            reset.open()
            ending.cancel()
        }
        try await eventually("a route reset to wait or Ana's session to end") {
            runner.startedAutomaticStopCount > 0 || ended.withLock { $0 }
        }
        #expect(runner.automaticNetworkCleanups == [.routeReset])
        await assertWaitingForCleanup(pair)
        reset.open()
        try await ending.value
        #expect(runner.routeResetPending)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        await pair.sessions.retryFailedCleanups(of: Self.phone)
        await pair.sessions.finishCleanup(Self.phone)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset])
        try await pair.hold(pair.ben, as: Self.ben)
        let status = try await pair.ben.callTool("network_status", on: Self.phone)
        #expect(status.text.contains(#""routeResetPending":false"#))
    }

    @Test(arguments: [false, true], [false, true])
    func turningOffCaptureWhileTheProxyReplyIsPending(tools: Bool, macReplacement: Bool) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await pair.sessions.state(of: Self.phone)?.sessionID)
        let reply = StopGate()
        let start = runner.enqueueStartHang(fails: false, report: true, afterReceiptGate: reply)
        start.open()
        let call = Task { try? await ana.callTool("network_start", on: Self.phone) }
        defer { reply.open(); call.cancel() }
        try await eventually("the proxy start to take effect") { runner.confirmedCaptureStartCount == 1 }
        if macReplacement {
            runner.stopCaptureOnMac(Self.phone)
            runner.startCaptureOnMac(Self.phone)
        }
        if tools {
            pair.loop.server.setAllowsBrowserTools(false)
        } else {
            pair.loop.server.setAllowsBrowserNetworkCapture(false)
        }
        reply.open()
        _ = await call.value
        if !macReplacement {
            try await eventually("revocation to stop the confirmed capture without a handover") {
                !runner.capturing(Self.phone)
            }
            #expect(runner.automaticNetworkCleanups == [.capture(1)])
        }
        #expect(await pair.sessions.state(of: Self.phone)?.sessionID == held)
        try await ana.endSession(on: Self.phone)
        #expect(runner.capturing(Self.phone) == macReplacement)
        #expect(runner.automaticNetworkCleanups.allSatisfy { $0 == .capture(1) })
        #expect(runner.maxConcurrentAutomaticStops <= 1)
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

    @Test(arguments: ["release", "network_status", "network_requests", "mac", "noReply", "start", "disabled"])
    func aFailedProxyResetKeepsTheNextPersonOffTheDevice(_ path: String) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        pair.runner.failResets(2, whileStarting: path == "start")
        if path == "mac" || path == "noReply" {
            pair.runner.startCaptureOnMac(Self.phone)
            if path == "noReply" { pair.runner.failNextStatus() }
        } else {
            _ = try? await pair.ana.callTool("network_start", on: Self.phone)
        }
        if path == "disabled" {
            pair.loop.server.setAllowsBrowserNetworkCapture(false)
            try await eventually("the first reset to fail") { pair.runner.routeResetPending }
        } else if path != "release" && path != "start" {
            _ = try? await pair.ana.callTool("network_stop", on: Self.phone)
            #expect(pair.runner.routeResetPending)
            if path == "network_status" || path == "network_requests" {
                _ = try await pair.ana.callTool(path, on: Self.phone, argumentsJSON: #"{"format":"json"}"#)
            }
        }
        try await pair.ana.endSession(on: Self.phone)
        #expect(!pair.runner.capturing(Self.phone))
        #expect(pair.runner.routeResetPending)
        #expect(pair.runner.startedCount("network_stop") == (["release", "start"].contains(path) ? 1 : 2))
        #expect(await pair.sessions.fleetInventory().unavailable[Self.phone] != nil)
        #expect(try await !pair.gets(pair.ben, as: Self.ben))
    }

    @Test func aFailedProxyResetCanBeRetriedForTheSameSession() async throws {
        let runner = Runner(movie: FileManager.default.temporaryDirectory.appending(path: "test.mp4"))
        let capture = BrowserNetworkCapture()
        capture.allowed = true
        let session = UUID()
        let call = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: Self.phone, tool: "network_start", argumentsJSON: "{}")
        _ = try await capture.run(call, deviceSession: session, on: runner)
        runner.failResets(1)
        func cleanup() async throws {
            try await capture.endCapture(on: Self.phone, of: session, clientID: "ana", name: "Ana", runner: runner)
        }
        await #expect(throws: RemoteToolRefusal.self) { try await cleanup() }
        #expect(capture.needsCleanup(Self.phone, for: session))
        try await cleanup()
        #expect(!capture.needsCleanup(Self.phone, for: session))
        #expect(!runner.routeResetPending)
        #expect(runner.startedCount("network_stop") == 2)
    }

    @Test(arguments: [false, true])
    func aFailedResetAfterConsentEndsLeavesALaterMacCaptureAlone(duringRetry: Bool) async throws {
        let runner = Runner(movie: FileManager.default.temporaryDirectory.appending(path: "test.mp4"))
        let capture = BrowserNetworkCapture()
        capture.allowed = true
        let session = UUID()
        let call = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: Self.phone, tool: "network_start", argumentsJSON: "{}")
        _ = try await capture.run(call, deviceSession: session, on: runner)
        runner.failResets(1)
        capture.allowed = false
        let stopped = AsyncStream<Void>.makeStream()
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in stopped.continuation.finish() }
        for await _ in stopped.stream {}
        #expect(runner.routeResetPending)
        if duringRetry {
            runner.replaceBeforeReset()
        } else {
            runner.startCaptureOnMac(Self.phone)
        }
        try await capture.endCapture(on: Self.phone, of: session, clientID: "ana", name: "Ana", runner: runner)
        #expect(runner.capturing(Self.phone))
        #expect(runner.startedCount("network_stop") == (duringRetry ? 2 : 1))
        #expect(!runner.routeResetPending)
        #expect(!capture.needsCleanup(Self.phone, for: session))
    }

    @Test func aSuccessfulProxyResetOnReleaseLetsTheNextPersonIn() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        pair.runner.failResets(1)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        _ = try? await pair.ana.callTool("network_stop", on: Self.phone)
        #expect(pair.runner.routeResetPending)
        try await pair.ana.endSession(on: Self.phone)
        #expect(!pair.runner.routeResetPending)
        #expect(pair.runner.startedCount("network_stop") == 2)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test(arguments: ["mac", "browser", "setup"])
    func aPendingResetLeavesALaterMacCaptureAlone(_ path: String) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        pair.runner.failResets(1, whileStarting: path == "setup")
        if path == "mac" {
            pair.runner.startCaptureOnMac(Self.phone)
        } else {
            _ = try? await pair.ana.callTool("network_start", on: Self.phone)
        }
        if path != "setup" { _ = try? await pair.ana.callTool("network_stop", on: Self.phone) }
        #expect(pair.runner.routeResetPending)
        pair.runner.startCaptureOnMac(Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.capturing(Self.phone))
        #expect(pair.runner.startedCount("network_stop") == (path == "setup" ? 0 : 1))
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test(arguments: [false, true])
    func retryingARouteCannotStopACaptureThatStartsDuringCleanup(disable: Bool) async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        pair.runner.failResets(1)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        _ = try? await pair.ana.callTool("network_stop", on: Self.phone)
        #expect(pair.runner.routeResetPending)
        pair.runner.replaceBeforeReset()
        if disable {
            pair.loop.server.setAllowsBrowserNetworkCapture(false)
            try await eventually("the route cleanup to finish") { !pair.runner.routeResetPending }
        }
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.startedCount("network_stop") == 2)
        #expect(pair.runner.capturing(Self.phone))
        try await pair.hold(pair.ben, as: Self.ben)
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

    /// Even unseen by the page, a capture the Mac stopped and started again is not the session's.
    @Test func aCaptureTheMacRestartedUnseenGoesOn() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        pair.runner.stopCaptureOnMac(Self.phone)
        pair.runner.startCaptureOnMac(Self.phone)
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.capturing(Self.phone), "Ana's session stopped the capture the Mac started")
        #expect(pair.runner.startedCount("network_stop") == 0)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// A person's cleanup that failed is tried again later; meanwhile the person at the Mac may
    /// have stopped the leftover capture and started one of their own, which the retry leaves on.
    @Test func aRetriedCleanupLeavesACaptureTheMacStartedSince() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        pair.runner.failNextStatus()
        try await pair.ana.endSession(on: Self.phone)
        try await HostSessionsTests.eventuallyAsync("the cleanup to fail") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        #expect(pair.runner.capturing(Self.phone))
        pair.runner.stopCaptureOnMac(Self.phone)
        pair.runner.startCaptureOnMac(Self.phone)
        await pair.sessions.retryFailedCleanups()
        await pair.sessions.finishCleanup(Self.phone)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == nil)
        #expect(pair.runner.capturing(Self.phone), "the retried cleanup stopped the Mac's own capture")
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// The retry still stops the session's own capture when it runs on.
    @Test func aRetriedCleanupStopsTheSessionsOwnCapture() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        pair.runner.failNextStatus()
        try await pair.ana.endSession(on: Self.phone)
        try await HostSessionsTests.eventuallyAsync("the cleanup to fail") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await pair.sessions.retryFailedCleanups()
        await pair.sessions.finishCleanup(Self.phone)
        #expect(!pair.runner.capturing(Self.phone), "Ana's capture goes on after the retry")
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == nil)
    }

    /// A person's cleanup given up on while its stop is still out (deaf to cancellation, as a
    /// proxy reset stuck behind another operation is) keeps the device refused: a retry waits for
    /// that stop instead of running beside it or taking its work for done, and the device is free
    /// once a try has put the network settings back. With `routeOnly`, the person stopped their
    /// capture but its route reset failed, so the cleanup is a route-only reset.
    @Test(arguments: [false, true])
    func aRetryWaitsForACleanupStillUnderWay(routeOnly: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        if routeOnly {
            pair.runner.failResets(1)
            _ = try? await pair.ana.callTool("network_stop", on: Self.phone)
            #expect(pair.runner.routeResetPending)
            #expect(!pair.runner.capturing(Self.phone))
        }
        let runner = pair.runner
        func leftover() -> Bool { runner.capturing(Self.phone) || runner.routeResetPending }
        let stops = runner.startedCount("network_stop")
        runner.hangNextStop(fails: true)
        let ana = pair.ana
        let ending = Task { try? await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await eventually("the cleanup's stop to start") { runner.startedCount("network_stop") == stops + 1 }
        clock.advance(by: DeviceSessions.cleanupLimit + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }

        // Retries, timed and asked for, while that stop is still out.
        clock.advance(by: DeviceSessions.firstRetry + 1)
        await pair.sessions.tick()
        await pair.sessions.retryFailedCleanups()
        #expect(try await !pair.gets(pair.ben, as: Self.ben))
        #expect(leftover())
        #expect(await pair.sessions.cleanupRefusal(Self.phone) != nil, "a retry took the stuck stop's work for done")
        #expect(runner.startedCount("network_stop") == stops + 1, "a retry ran beside the stuck stop")
        #expect(runner.maxConcurrentStops == 1)

        // The stuck stop fails at last; the retry waiting for it tries again, and that succeeds.
        runner.release()
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await pair.sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(!leftover())
        #expect(runner.startedCount("network_stop") == stops + 2)
        #expect(runner.maxConcurrentStops == 1)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// A delayed browser `network_stop` that succeeds after `cleanupLimit` frees the device
    /// immediately without running a second `network_stop`, including when `network_status`
    /// honours task cancellation (as production `AgentToolRunner` does).
    @Test(arguments: [false, true])
    func aDelayedBrowserStopSucceedingAfterTimeoutReleasesImmediately(cancelAwareStatus: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        pair.runner.setCancelAwareStatus(cancelAwareStatus)
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        let runner = pair.runner
        runner.hangNextStop(fails: false)
        let ana = pair.ana
        let ending = Task { try? await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await eventually("the cleanup's stop to start") { runner.startedCount("network_stop") == 1 }
        clock.advance(by: DeviceSessions.cleanupLimit + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }

        // Release without advancing clock to `firstRetry`: delayed stop succeeds and frees immediately.
        runner.release()
        try await HostSessionsTests.eventuallyAsync("the phone to be free immediately") {
            await pair.sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.startedCount("network_stop") == 1)
        #expect(runner.maxConcurrentStops == 1)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// When `network_status` honours cancellation and a delayed `network_stop` genuinely fails,
    /// the device stays refused and follows backoff without spinning.
    @Test func aDelayedBrowserStopFailingWithCancelAwareStatusKeepsBackoff() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        pair.runner.setCancelAwareStatus(true)
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        let runner = pair.runner
        runner.hangNextStop(fails: true)
        let ana = pair.ana
        let ending = Task { try? await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await eventually("the cleanup's stop to start") { runner.startedCount("network_stop") == 1 }
        clock.advance(by: DeviceSessions.cleanupLimit + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }

        runner.release()
        try await HostSessionsTests.eventuallyAsync("the delayed stop to settle as failed") {
            await pair.sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "network" && $0.attempt == nil
            } == true
        }
        #expect(runner.startedCount("network_stop") == 1)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        clock.advance(by: DeviceSessions.firstRetry)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("the retry to succeed") {
            await pair.sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.startedCount("network_stop") == 2)
        #expect(runner.maxConcurrentStops == 1)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// A late browser `network_stop` registering a replacement cleanup while a timed-out
    /// `endCapture` (N1) is still running waits for N1 without overlapping automatic stops. With
    /// `leavesPendingReset == false`, N2 leaves a Mac capture started in the meantime alone. With
    /// `leavesPendingReset == true`, N1 leaves `routeResetPending` set and throws so only an
    /// immediately queued N2 can finish the `.routeReset` without advancing the retry clock.
    @Test(arguments: [false, true])
    func aLateBrowserNetworkCleanupWaitsForInFlightStopAndKeepsMacCapture(leavesPendingReset: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        let runner = pair.runner
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        let ana = pair.ana
        // First stop is Ana's withdrawn ordinary call (`networkCleanup == nil`); second stop is
        // the session's automatic `endCapture` (N1) that hangs past `cleanupLimit`.
        let lateGate = runner.enqueueStopHang(fails: true)
        let cleanupGate = runner.enqueueStopHang(fails: false)
        defer {
            lateGate.open()
            cleanupGate.open()
        }
        let lateStop = Task { try? await ana.callTool("network_stop", on: Self.phone) }
        defer { lateStop.cancel() }
        try await eventually("late ordinary network_stop to start") {
            runner.startedCount("network_stop") == 1 && runner.startedAutomaticStopCount == 0
        }
        // End the session without awaiting its reply before advancing the manual clock.
        let ending = Task { try await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("the session drain to start") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        await pair.sessions.tick()
        // For a browser session, overdue calls move to lateWork while automatic cleanup N1 runs at once.
        try await eventually("automatic endCapture N1 to start") {
            runner.startedAutomaticStopCount == 1 && runner.startedCount("network_stop") == 2
        }
        clock.advance(by: DeviceSessions.cleanupLimit + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("N1 to time out into failedCleanups") {
            await pair.sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "network" && $0.attempt != nil
            } == true
        }
        // Join the end-session reply only after N1 has timed out and handed off.
        try await ending.value
        // Now the late call returns and attaches replacement cleanup N2 to N1 while N1 is still out.
        lateGate.open()
        _ = await lateStop.value
        try await HostSessionsTests.eventuallyAsync("replacement N2 to attach to N1") {
            let noDrain = await pair.sessions.drains[Self.phone] == nil
            let attached = await pair.sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "network" && $0.attempt != nil && $0.replacement != nil
            } == true
            return noDrain && attached
        }
        #expect(runner.startedAutomaticStopCount == 1, "N2 overlapped the in-flight N1")
        #expect(runner.maxConcurrentAutomaticStops == 1)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        if leavesPendingReset {
            // N1 stops capture #1 but leaves routeResetPending = true and throws; without N2
            // running immediately (no clock advance), the device would stay refused until firstRetry.
            runner.failResets(1)
            cleanupGate.open()
            try await HostSessionsTests.eventuallyAsync("N2 to finish the pending route reset") {
                await pair.sessions.cleanupRefusal(Self.phone) == nil
            }
            #expect(!runner.capturing(Self.phone))
            #expect(!runner.routeResetPending)
            #expect(runner.startedAutomaticStopCount == 2)
            #expect(runner.automaticNetworkCleanups == [.capture(1), .routeReset])
        } else {
            // Release N1 (stops capture #1) and start a Mac capture #2; N2 must leave #2 alone.
            runner.startCaptureOnMac(Self.phone)
            cleanupGate.open()
            try await HostSessionsTests.eventuallyAsync("phone to be free with Mac capture intact") {
                await pair.sessions.cleanupRefusal(Self.phone) == nil
            }
            #expect(runner.capturing(Self.phone), "cleanup stopped the Mac's replacement capture")
        }
        #expect(runner.maxConcurrentAutomaticStops == 1)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    /// A clean poll may retire the capture receipt while its disconnect stop still runs.
    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func aCleanPollKeepsTheHandoverWaitingForDisconnectStop(_ poll: String, stopHasActed: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        pair.loop.server.setBrowserCaptureGrace(.zero)
        let desktop = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { desktop.close() }
        let runner = pair.runner
        let sessions = pair.sessions
        let json = #"{"format":"json"}"#

        try await pair.hold(pair.ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        let start = try await pair.ana.callTool("network_start", on: Self.phone)
        try #require(!start.isError)
        let captureID = try #require(runner.captureID(on: Self.phone))

        // The second pairing keeps Ana's hold open when the capture's pairing leaves.
        desktop.show([Self.phone])
        let live = try await desktop.callTool("network_status", on: Self.phone, argumentsJSON: json)
        try #require(!live.isError && live.text.contains(#""capturing":true"#))
        let gate = stopHasActed ? runner.delayReply(to: "network_stop") : runner.enqueueStopHang(fails: false)
        defer { gate.open() }
        pair.ana.close()
        if stopHasActed {
            try await eventually("disconnect stop to pause after acting") { runner.pausedReply(to: "network_stop") }
        } else {
            try await eventually("disconnect stop to reach the proxy") { runner.startedAutomaticStopCount == 1 }
            try #require(runner.captureID(on: Self.phone) == captureID)
            // The Mac restored routing while the conditional Stop waited to act.
            runner.stopCaptureOnMac(Self.phone)
        }
        try #require(runner.automaticNetworkCleanups == [.capture(captureID)])
        try #require(await sessions.state(of: Self.phone)?.sessionID == held)
        let clean = try await desktop.callTool(poll, on: Self.phone, argumentsJSON: json)
        try #require(!clean.isError && clean.text.contains(#""capturing":false"#))
        try #require(clean.text.contains(#""routeResetPending":false"#))

        let answered = Shared(false)
        let ending = Task {
            defer { answered.withLock { $0 = true } }
            try await desktop.endSession(on: Self.phone)
        }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("Ana's hold to end") {
            await sessions.state(of: Self.phone) == nil
        }

        let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
        #expect(!sibling.isError)
        let reads = runner.startedCount("network_status")
        for browser in [pair.ben, desktop] {
            let refusal = await HostSessionsTests.failure {
                _ = try await browser.callTool("network_status", on: Self.phone)
            }
            try #require(refusal?.code == .busy, "A browser got the phone before the automatic Stop returned")
        }
        #expect(await sessions.agentCall(Self.phone) == .cleaningUp)
        #expect(runner.startedCount("network_status") == reads)
        #expect(await sessions.state(of: Self.phone) == nil)
        try #require(runner.hasActiveAutomaticStop)

        // Reclaim on the first request after Stop returns, with no cleanup deadline or retry elapsed.
        gate.open()
        try await eventually("end-session reply after releasing Stop") { answered.withLock { $0 } }
        try await ending.value
        try #require(await sessions.cleanupRefusal(Self.phone) == nil)
        let reclaimed = try await pair.ben.callTool("network_status", on: Self.phone)
        #expect(!reclaimed.isError)
        let next = try #require(await sessions.state(of: Self.phone))
        #expect(next.holder.person?.memberID == Self.ben.id && next.sessionID != held)
        #expect(!runner.hasActiveAutomaticStop)
        #expect(runner.startedCount("network_stop") == 1)
    }

    @Test(arguments: [false, true])
    func aCleanLateBrowserStopAllowsImmediateReclaim(lostReply: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        let runner = pair.runner
        let gate = runner.enqueueStopHang(fails: false)
        defer {
            gate.open()
            runner.release()
            pair.close()
        }
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        if lostReply { runner.loseStopReply() }
        let stop = Task { try? await pair.ana.callTool("network_stop", on: Self.phone) }
        defer { stop.cancel() }
        try await eventually("ordinary stop to reach the proxy") { runner.startedCount("network_stop") == 1 }

        // The original stop outlives the session. Automatic cleanup cannot
        // read status and leaves the device blocked until its first retry.
        runner.failNextStatus()
        let ending = Task { try await pair.ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("session drain to start") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("pending automatic cleanup") {
            await pair.sessions.hasRouteRetry(on: Self.phone, at: clock.now.addingTimeInterval(DeviceSessions.firstRetry))
        }
        try await ending.value
        #expect(runner.capturing(Self.phone))
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        let reads = runner.startedCount("network_status")

        // Let the ordinary stop succeed without advancing to the retry.
        clock.advance(by: 5)
        gate.open()
        _ = await stop.value
        try await HostSessionsTests.eventuallyAsync("last ticket and drain to finish") {
            let late = await pair.sessions.lateWork[Self.phone]
            let drain = await pair.sessions.drains[Self.phone]
            return late == nil && drain == nil
        }
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.startedCount("network_status") == reads + (lostReply ? 1 : 0))
        #expect(runner.startedCount("network_stop") == 1)
        #expect(await pair.sessions.failedCleanups[Self.phone]?.timer == nil)
        try #require(await pair.sessions.cleanupRefusal(Self.phone) == nil)
        try await pair.hold(pair.ben, as: Self.ben)
        clock.advance(by: DeviceSessions.firstRetry)
        await pair.sessions.tick()
        #expect(runner.startedCount("network_stop") == 1)
        #expect(runner.startedAutomaticStopCount == 0)
    }

    enum OverlappingStopChange: String, CaseIterable, CustomTestStringConvertible {
        case clean, newPendingRoute, macReplacement, staleSetup, staleSetupWithOpenHold

        var testDescription: String { rawValue }
    }

    @Test(arguments: OverlappingStopChange.allCases, [false, true])
    func overlappingLateBrowserStopsReconcileTheirStatusReplies(
        _ change: OverlappingStopChange, lost: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let otherTab = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { otherTab.close() }
        let runner = pair.runner
        let sessions = pair.sessions
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        let capture = try await ana.callTool("network_start", on: Self.phone)
        try #require(!capture.isError && runner.capturing(Self.phone))
        let originalCaptureID = try #require(runner.captureID(on: Self.phone))

        let firstDispatch = runner.enqueueStopHang(fails: false)
        let first = Task { _ = try? await ana.callTool("network_stop", on: Self.phone) }
        defer {
            firstDispatch.open()
            first.cancel()
        }
        try await eventually("the first ordinary Stop to reach the proxy") { firstDispatch.isWaiting }

        let lastDispatch = runner.enqueueStopHang(fails: false)
        let last = Task { _ = try? await otherTab.callTool("network_stop", on: Self.phone) }
        defer {
            lastDispatch.open()
            last.cancel()
        }
        try await eventually("the other tab's Stop to reach the proxy") { lastDispatch.isWaiting }
        try #require(await sessions.state(of: Self.phone)?.sessionID == held)

        let staleSetup = change == .staleSetup || change == .staleSetupWithOpenHold
        let setupDispatch = staleSetup || change == .newPendingRoute
            ? runner.enqueueStartHang(fails: false, report: true) : nil
        let setup = setupDispatch.map { _ in
            Task { _ = try? await ana.callTool("network_start", on: Self.phone) }
        }
        defer {
            setupDispatch?.open()
            setup?.cancel()
        }
        if let setupDispatch {
            try await eventually("the setup to reach the proxy") { setupDispatch.isWaiting }
        }

        // Both Stops outlive the call wait in the handover cases. The first cleanup cannot read status.
        func endWithFailedCleanup() async throws -> (deadline: Date, timerID: UUID) {
            runner.failNextStatus()
            let ending = Task { try await ana.endSession(on: Self.phone) }
            defer { ending.cancel() }
            try await HostSessionsTests.eventuallyAsync("the session drain to start") {
                await sessions.drains[Self.phone] != nil
            }
            let callDeadline = try #require(await sessions.drains[Self.phone]?.deadline)
            clock.advance(by: callDeadline.timeIntervalSince(clock.now) + 1)
            let retryAt = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
            try await HostSessionsTests.eventuallyAsync("the first cleanup to arm a route retry") {
                guard await sessions.hasRouteRetry(on: Self.phone, at: retryAt) else { return false }
                return clock.sleeperCount == 2
            }
            try await ending.value
            let timerID = try #require(await sessions.failedCleanups[Self.phone]?.timerID)
            return (retryAt, timerID)
        }

        var retry: (deadline: Date, timerID: UUID)? = nil
        if !staleSetup {
            retry = try await endWithFailedCleanup()
            clock.advance(by: 5)
        }
        let readsBeforeFirstStop = runner.startedCount("network_status")
        let pendingReply = runner.delayReply(to: "network_status")
        defer { pendingReply.open() }
        runner.failResets(1)
        firstDispatch.open()
        try await eventually("the failed Stop's pending status reply to pause") { pendingReply.isWaiting }
        try #require(!runner.capturing(Self.phone) && runner.routeResetPending)
        try #require(runner.startedCount("network_status") == readsBeforeFirstStop + 1)

        // A and S both sample pending before B acts. S's status stays gated through B's first reply.
        let staleReply = staleSetup ? runner.delayReply(to: "network_status") : nil
        defer { staleReply?.open() }
        if let staleReply, let setupDispatch {
            runner.failResets(0, whileStarting: true)
            setupDispatch.open()
            try await eventually("the failed setup's pending status reply to pause") { staleReply.isWaiting }
            try #require(runner.startedCount("network_status") == readsBeforeFirstStop + 2)
            try #require(!runner.capturing(Self.phone) && runner.routeResetPending)
            if change == .staleSetup {
                retry = try await endWithFailedCleanup()
                clock.advance(by: 5)
                try #require(await sessions.lateWork[Self.phone]?.calls.count == 3)
            }
        }

        let readsBeforeLastStop = runner.startedCount("network_status")
        let cleanReply = runner.delayReply(to: lost ? "network_status" : "network_stop")
        defer { cleanReply.open() }
        if lost { runner.loseStopReply() }
        lastDispatch.open()
        try await eventually("the pending status and clean Stop replies to pause") {
            pendingReply.isWaiting && cleanReply.isWaiting
        }
        try #require(runner.startedCount("network_status") == readsBeforeLastStop + (lost ? 1 : 0))
        try #require(!runner.capturing(Self.phone) && !runner.routeResetPending)

        let sibling = "FAKE-IPAD"
        try await pair.hold(pair.ben, as: Self.ben, device: sibling)
        let siblingStatus = try await pair.ben.callTool("network_status", on: sibling)
        #expect(!siblingStatus.isError)
        if retry != nil { await assertWaitingForCleanup(pair) }

        // Publish the pending result while the clean result still holds its older owner snapshot.
        pendingReply.open()
        await first.value
        try #require(cleanReply.isWaiting)
        var replacementID: UInt64? = nil
        if change == .macReplacement {
            runner.startCaptureOnMac(Self.phone)
            let replacement = try #require(runner.captureID(on: Self.phone))
            try #require(replacement != originalCaptureID)
            replacementID = replacement
        }
        // The control leaves a genuinely newer pending route after B restores routing.
        if change == .newPendingRoute, let setupDispatch, let setup {
            runner.failResets(0, whileStarting: true)
            setupDispatch.open()
            await setup.value
            try #require(runner.routeResetPending && cleanReply.isWaiting)
        }
        if let staleReply, let setup {
            let recheck = runner.delayReply(to: "network_status")
            defer { recheck.open() }
            cleanReply.open()
            try await eventually("the last Stop's clean recheck to pause") { recheck.isWaiting }
            try #require(staleReply.isWaiting && !runner.capturing(Self.phone) && !runner.routeResetPending)
            staleReply.open()
            await setup.value
            try #require(recheck.isWaiting)
            if retry != nil {
                try #require(await sessions.lateWork[Self.phone]?.calls.count == 1)
                await assertWaitingForCleanup(pair)
            }
            recheck.open()
        } else {
            cleanReply.open()
        }
        await last.value
        try await HostSessionsTests.eventuallyAsync("the late calls and drain to finish") {
            guard await sessions.lateWork[Self.phone] == nil else { return false }
            return await sessions.drains[Self.phone] == nil
        }

        #expect(runner.startedCount("network_stop") == 2)
        #expect(runner.automaticNetworkCleanups.isEmpty)
        #expect(runner.captureID(on: Self.phone) == replacementID)
        if change == .newPendingRoute {
            let retry = try #require(retry)
            try #require(runner.routeResetPending)
            try #require(await sessions.failedCleanups[Self.phone]?.timerDeadline == retry.deadline)
            #expect(await sessions.failedCleanups[Self.phone]?.timerID == retry.timerID)
            #expect(clock.sleeperCount == 1)
            await assertWaitingForCleanup(pair)

            clock.advance(by: retry.deadline.timeIntervalSince(clock.now))
            try await HostSessionsTests.eventuallyAsync("the needed reset to finish at its original deadline") {
                guard await sessions.cleanupRefusal(Self.phone) == nil else { return false }
                return clock.sleeperCount == 0
            }
            #expect(runner.automaticNetworkCleanups == [.routeReset])
            #expect(runner.startedCount("network_stop") == 3)
        } else {
            if let retry { #expect(clock.now < retry.deadline) }
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
        }
        #expect(!runner.routeResetPending)

        if change == .staleSetupWithOpenHold {
            try #require(await sessions.state(of: Self.phone)?.sessionID == held)
            try #require(
                await !sessions.hasHeldNetworkCleanup(on: Self.phone),
                "The clean route left a network cleanup on the open hold"
            )
            let readsBeforeEnding = runner.startedCount("network_status")
            try await ana.endSession(on: Self.phone)
            #expect(runner.startedCount("network_status") == readsBeforeEnding)
        }

        let reclaimed = try await pair.ben.callTool("network_status", on: Self.phone)
        #expect(!reclaimed.isError)
        let next = try #require(await sessions.state(of: Self.phone))
        #expect(next.holder.person?.memberID == Self.ben.id && next.sessionID != held)
        #expect(runner.captureID(on: Self.phone) == replacementID)
    }

    /// A late browser `network_stop` failure arriving during the grace period while another
    /// overdue call stays out must preserve the existing failed cleanup's armed retry timer
    /// instead of cancelling it and deferring the replacement until `lateCleanupWait`.
    @Test func aLateBrowserStopReplacesAFailedCleanupWithoutDelayingItsRetry() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        let runner = pair.runner
        try await pair.hold(pair.ana, as: Self.ana)
        _ = try await pair.ana.callTool("network_start", on: Self.phone)
        let ana = pair.ana
        let stopGate = runner.enqueueStopHang(fails: true)
        defer { stopGate.open() }
        let lateStop = Task { try? await ana.callTool("network_stop", on: Self.phone) }
        let lateLocation = Task {
            try? await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#)
        }
        defer {
            lateStop.cancel()
            lateLocation.cancel()
        }
        try await eventually("both overdue calls to start") {
            runner.startedCount("network_stop") == 1 && runner.startedCount("set_location") == 1
        }
        // Make N1's initial status read fail so it enters `failedCleanups` with a retry at t=30.
        runner.failNextStatus()
        let ending = Task { try await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("the session drain to start") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("N1 to fail and arm its retry timer") {
            let noDrain = await pair.sessions.drains[Self.phone] == nil
            let failed = await pair.sessions.failedCleanups[Self.phone]
            return noDrain && failed?.timer != nil && clock.sleeperCount >= 1 && failed?.cleanups.contains {
                $0.kind == "network" && $0.attempt == nil
            } == true
        }
        try await ending.value
        #expect(runner.capturing(Self.phone))
        #expect(runner.startedAutomaticStopCount == 0)
        // At t=5, release only the ordinary network_stop with failure while set_location stays out.
        clock.advance(by: 5)
        await pair.sessions.tick()
        stopGate.open()
        _ = await lateStop.value
        try await HostSessionsTests.eventuallyAsync("late stop to finish without cancelling retry timer") {
            let calls = await pair.sessions.lateWork[Self.phone]?.calls.count
            let failed = await pair.sessions.failedCleanups[Self.phone]
            return calls == 1 && failed?.timer != nil && failed?.cleanups.contains {
                $0.kind == "network" && $0.attempt == nil
            } == true
        }
        // Advance to the original t=30 deadline (not t=60 grace expiry): N2 clears the capture.
        clock.advance(by: DeviceSessions.firstRetry - 5)
        await pair.sessions.tick()
        try await eventually("replacement cleanup to stop the capture at t=30") {
            runner.startedAutomaticStopCount == 1 && !runner.capturing(Self.phone)
        }
        try await HostSessionsTests.eventuallyAsync("failed cleanup queue to clear while set_location stays out") {
            await pair.sessions.finishedBrowserCleanups(on: Self.phone)
        }
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Releasing the second overdue call frees the device with no extra automatic stop.
        runner.release()
        _ = await lateLocation.value
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await pair.sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(runner.startedAutomaticStopCount == 1)
        try await pair.hold(pair.ben, as: Self.ben)
        await pair.sessions.endAll()
    }

    private struct LateStartAfterRouteReset {
        let clock: ManualSessionClock
        let pair: Pair
        let gate: StopGate
        let start: Task<Void, Never>
        let ending: Task<Void, any Error>
        let oldRetry: Task<Void, Never>
        let lateTimer: Task<Void, Never>
    }

    /// Leaves Ana with a route-only owner whose first automatic reset failed, one late
    /// `network_start` waiting at `gate`, and both the retry and late-work timers armed.
    private func prepareLateStartAfterFailedRouteReset(
        afterReceiptGate: StopGate? = nil
    ) async throws -> LateStartAfterRouteReset {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        let runner = pair.runner
        let ana = pair.ana
        var start: Task<Void, Never>?
        var ending: Task<Void, any Error>?
        var keepOpen = false
        defer {
            if !keepOpen {
                afterReceiptGate?.open()
                start?.cancel()
                ending?.cancel()
                pair.close()
            }
        }
        try await pair.hold(ana, as: Self.ana)
        runner.failResets(0, whileStarting: true)
        let first = try await ana.callTool("network_start", on: Self.phone)
        #expect(first.isError)
        #expect(runner.routeResetPending)

        runner.failResets(1)
        let gate = runner.enqueueStartHang(fails: true, report: true, afterReceiptGate: afterReceiptGate)
        defer { if !keepOpen { gate.open() } }
        let startTask = Task { _ = try? await ana.callTool("network_start", on: Self.phone) }
        start = startTask
        try await eventually("the second start to reach the proxy") { runner.startedCount("network_start") == 2 }
        let endingTask = Task { try await ana.endSession(on: Self.phone) }
        ending = endingTask
        try await HostSessionsTests.eventuallyAsync("the session drain to start") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        await pair.sessions.tick()
        let expectedRetry = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the failed route reset to arm its retry") {
            guard await pair.sessions.hasRouteRetry(on: Self.phone, at: expectedRetry) else { return false }
            // Creating a timer task and registering its sleep are separate operations.
            return runner.startedAutomaticStopCount == 1 && clock.sleeperCount == 2
        }
        try await endingTask.value
        #expect(runner.routeResetPending)
        #expect(clock.sleeperCount == 2)
        let oldRetry = try #require(await pair.sessions.failedCleanups[Self.phone]?.timer)
        let lateTimer = try #require(await pair.sessions.lateWork[Self.phone]?.timer)
        keepOpen = true
        return LateStartAfterRouteReset(
            clock: clock, pair: pair, gate: gate, start: startTask,
            ending: endingTask, oldRetry: oldRetry, lateTimer: lateTimer
        )
    }

    private func expectHeldLateStopThenHandOver(
        _ setup: LateStartAfterRouteReset,
        stopGate: StopGate,
        expectedCleanups: [RemoteToolCall.NetworkCleanup],
        routeOnly: Bool
    ) async throws {
        let pair = setup.pair
        let runner = pair.runner
        let clock = setup.clock
        try await HostSessionsTests.eventuallyAsync("the late stop to start and hold the device") {
            guard runner.startedAutomaticStopCount == expectedCleanups.count else { return false }
            guard await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp else { return false }
            return routeOnly ? runner.routeResetPending : runner.capturing(Self.phone)
        }
        await setup.lateTimer.value
        #expect(runner.automaticNetworkCleanups == expectedCleanups)
        #expect(await pair.sessions.lateWork[Self.phone] == nil)
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(await pair.sessions.drains[Self.phone] != nil)
        #expect(runner.maxConcurrentAutomaticStops == 1)
        let beforeStatus = runner.startedCount("network_status")
        let refusal = await HostSessionsTests.failure {
            _ = try await pair.ben.callTool("network_status", on: Self.phone)
        }
        #expect(refusal?.code == .busy)
        #expect(runner.startedCount("network_status") == beforeStatus)
        #expect(await pair.sessions.state(of: Self.phone) == nil)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp)

        stopGate.open()
        try await HostSessionsTests.eventuallyAsync("the last late call and its cleanup to finish") {
            guard await pair.sessions.cleanupRefusal(Self.phone) == nil else { return false }
            guard await pair.sessions.finishedBrowserCleanups(on: Self.phone) else { return false }
            guard await pair.sessions.lateWork[Self.phone] == nil else { return false }
            return clock.sleeperCount == 0
        }
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.automaticNetworkCleanups == expectedCleanups)
        #expect(runner.maxConcurrentAutomaticStops == 1)
        #expect(clock.sleeperCount == 0)
        try await pair.hold(pair.ben, as: Self.ben)
        await pair.sessions.endAll()
        #expect(clock.sleeperCount == 0)
    }

    /// The old route can finish resetting while the next start is still in the proxy.
    /// A failure after that point can leave a new capture or another route to clean up.
    @Test(arguments: [false, true], [false, true])
    func aLateStartStillNeedsCleanupAfterTheOldRouteWasReset(routeOnly: Bool, losesStatus: Bool) async throws {
        let setup = try await prepareLateStartAfterFailedRouteReset()
        let clock = setup.clock
        let pair = setup.pair
        let runner = pair.runner
        defer {
            setup.gate.open()
            setup.start.cancel()
            setup.ending.cancel()
            pair.close()
        }
        clock.advance(by: DeviceSessions.firstRetry)
        await pair.sessions.tick()
        await setup.oldRetry.value
        try await HostSessionsTests.eventuallyAsync("the retry to retire the previous route") {
            guard runner.startedAutomaticStopCount == 2 else { return false }
            guard await pair.sessions.finishedBrowserCleanups(on: Self.phone) else { return false }
            return clock.sleeperCount == 1
        }
        #expect(!runner.routeResetPending)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        let stopGate = runner.enqueueStopHang(fails: false)
        defer { stopGate.open() }
        runner.failResets(0, whileStarting: routeOnly)
        if losesStatus { runner.failNextStatus() }
        setup.gate.open()
        await setup.start.value
        try await expectHeldLateStopThenHandOver(
            setup,
            stopGate: stopGate,
            expectedCleanups: [.routeReset, .routeReset, routeOnly ? .routeReset : .capture(1)],
            routeOnly: routeOnly
        )
    }

    /// The late start can turn capture on before the old route-reset retry reads status.
    /// The retry retires the route-only owner without a stop, and the start must still
    /// reclaim the empty slot and hold handover until the new capture is stopped.
    @Test(arguments: [false, true])
    func aLateStartStillNeedsCleanupWhenRetrySeesTheNewCapture(losesStatus: Bool) async throws {
        let afterReceiptGate = StopGate()
        let setup = try await prepareLateStartAfterFailedRouteReset(afterReceiptGate: afterReceiptGate)
        let clock = setup.clock
        let pair = setup.pair
        let runner = pair.runner
        defer {
            setup.gate.open()
            afterReceiptGate.open()
            setup.start.cancel()
            setup.ending.cancel()
            pair.close()
        }
        runner.failResets(0, whileStarting: false)
        setup.gate.open()
        try await eventually("the late start to confirm its capture before returning") {
            runner.confirmedCaptureStartCount == 1
        }
        #expect(runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.startedAutomaticStopCount == 1)

        clock.advance(by: DeviceSessions.firstRetry)
        await pair.sessions.tick()
        await setup.oldRetry.value
        try await HostSessionsTests.eventuallyAsync("the retry to retire the route-only owner without a stop") {
            guard await pair.sessions.finishedBrowserCleanups(on: Self.phone) else { return false }
            return clock.sleeperCount == 1
        }
        #expect(runner.startedAutomaticStopCount == 1)
        #expect(runner.automaticNetworkCleanups == [.routeReset])
        #expect(runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(await pair.sessions.lateWork[Self.phone]?.calls.count == 1)

        let stopGate = runner.enqueueStopHang(fails: false)
        defer { stopGate.open() }
        if losesStatus { runner.failNextStatus() }
        afterReceiptGate.open()
        await setup.start.value
        try await expectHeldLateStopThenHandOver(
            setup,
            stopGate: stopGate,
            expectedCleanups: [.routeReset, .capture(1)],
            routeOnly: false
        )
    }

    /// A late browser `network_start` after a failed route-reset cleanup must take the fresh-stop
    /// path (`updatingFailedStop: false`), replacing the old failed cleanup and starting a fresh
    /// `endCapture` at once instead of inheriting the route reset's backoff.
    @Test(arguments: [false, true])
    func aLateBrowserStartReplacesAFailedCleanupWithAFreshStop(failsAfterStarting: Bool) async throws {
        let other = "FAKE-IPAD"
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer {
            pair.runner.release()
            pair.close()
        }
        let runner = pair.runner
        try await pair.hold(pair.ana, as: Self.ana)
        // Leave a pending route reset so the browser owns a route-only cleanup in "network".
        runner.failResets(1, whileStarting: true)
        let first = try await pair.ana.callTool("network_start", on: Self.phone)
        #expect(first.isError)
        #expect(runner.routeResetPending)
        #expect(!runner.capturing(Self.phone))
        // Hang the second network_start past grace so it completes late after the reset failed twice.
        runner.failResets(0, whileStarting: false)
        let startGate = runner.enqueueStartHang(fails: failsAfterStarting)
        defer { startGate.open() }
        let ana = pair.ana
        let lateStart = Task { try? await ana.callTool("network_start", on: Self.phone) }
        let lateLocation = Task {
            try? await ana.callTool("set_location", on: Self.phone, argumentsJSON: #"{"latitude":0,"longitude":0}"#)
        }
        defer {
            lateStart.cancel()
            lateLocation.cancel()
        }
        try await eventually("both overdue calls to start") {
            runner.startedCount("network_start") == 2 && runner.startedCount("set_location") == 1
        }
        runner.failResets(2)
        let ending = Task { try await ana.endSession(on: Self.phone) }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("the session drain to start") {
            await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        clock.advance(by: 60 + DeviceSessions.callSlack + 1)
        await pair.sessions.tick()
        for attempt in 1...2 {
            if attempt == 2 {
                clock.advance(by: DeviceSessions.firstRetry)
                await pair.sessions.tick()
            }
            let expectedRetry = clock.now.addingTimeInterval(DeviceSessions.firstRetry * pow(2, Double(attempt - 1)))
            try await HostSessionsTests.eventuallyAsync("route reset attempt \(attempt) to fail and arm timer") {
                let noDrain = await pair.sessions.drains[Self.phone] == nil
                let failed = await pair.sessions.failedCleanups[Self.phone]
                let hasNetwork = failed?.cleanups.contains {
                    $0.kind == "network" && $0.attempt == nil && $0.retries == attempt - 1 &&
                        $0.retryAt == expectedRetry
                } == true
                return noDrain && runner.startedAutomaticStopCount == attempt &&
                    failed?.timer != nil && failed?.timerDeadline == expectedRetry && hasNetwork
            }
        }
        try await ending.value
        let oldRetry = try #require(await pair.sessions.failedCleanups[Self.phone]?.timer)
        let grace = try #require(await pair.sessions.lateWork[Self.phone]?.timer)
        // The old route reset is due at t=90. Start a new capture at t=35.
        clock.advance(by: 5)
        await pair.sessions.tick()
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // An independent device remains usable while the phone is quarantined.
        try await pair.hold(pair.ben, as: Self.ben, device: other)
        #expect(await pair.sessions.cleanupRefusal(other) == nil)
        // Gate the new capture's first automatic stop and fail its reset once to check fresh backoff.
        let freshStopGate = runner.enqueueStopHang(fails: false)
        defer { freshStopGate.open() }
        runner.failResets(1)
        startGate.open()
        _ = await lateStart.value
        try await eventually("the new capture to get an immediate fresh stop") {
            runner.startedAutomaticStopCount == 3 && runner.capturing(Self.phone)
        }
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset, .capture(1)])
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(runner.maxConcurrentAutomaticStops == 1)
        // Release the fresh stop: capture #1 stops, route reset fails once, retry starts at retries == 0.
        freshStopGate.open()
        let expectedCaptureRetry = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the fresh stop's failure to settle with retries == 0") {
            let noDrain = await pair.sessions.drains[Self.phone] == nil
            let failed = await pair.sessions.failedCleanups[Self.phone]
            let entry = failed?.cleanups.first { $0.kind == "network" && $0.attempt == nil }
            return noDrain && entry?.retries == 0 && entry?.retryAt == expectedCaptureRetry &&
                failed?.timer != nil && failed?.timerDeadline == expectedCaptureRetry
        }
        #expect(!runner.capturing(Self.phone))
        #expect(runner.routeResetPending)
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Let the grace task finish at t=64, one second before the new retry is due.
        clock.advance(by: DeviceSessions.firstRetry - 1)
        await pair.sessions.tick()
        await grace.value
        #expect(await pair.sessions.lateWork[Self.phone]?.timer == nil)
        #expect(await pair.sessions.failedCleanups[Self.phone]?.timerDeadline == expectedCaptureRetry)
        #expect(runner.startedAutomaticStopCount == 3)
        clock.advance(by: 1)
        await pair.sessions.tick()
        try await HostSessionsTests.eventuallyAsync("the capture's own retry to clear") {
            guard runner.startedAutomaticStopCount == 4 else { return false }
            return await pair.sessions.finishedBrowserCleanups(on: Self.phone)
        }
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset, .capture(1), .routeReset])
        // The second overdue call is still out, so the phone stays unavailable until it returns.
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        let refusal = await HostSessionsTests.failure {
            _ = try await pair.ben.callTool("network_status", on: Self.phone)
        }
        #expect(refusal?.code == .busy)
        // Releasing set_location frees the phone with no extra stop, and past the old t=90 deadline nothing fires.
        runner.release()
        _ = await lateLocation.value
        try await HostSessionsTests.eventuallyAsync("the phone to be free once the late call returns") {
            await pair.sessions.cleanupRefusal(Self.phone) == nil
        }
        clock.advance(by: DeviceSessions.firstRetry)
        await pair.sessions.tick()
        await oldRetry.value
        #expect(await pair.sessions.cleanupRefusal(Self.phone) == nil)
        #expect(runner.startedAutomaticStopCount == 4)
        #expect(runner.maxConcurrentAutomaticStops == 1)
        try await pair.hold(pair.ben, as: Self.ben)
        await pair.sessions.endAll()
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

    @Test func browserHistoryToolsGetTheOriginalGrantTimeUntilHandover() async throws {
        let pair = try await Pair()
        defer { pair.close() }
        try await pair.hold(pair.ana, as: Self.ana)
        let first = try await pair.ana.callTool("read_logs", on: Self.phone)
        for tool in ["list_crash_reports", "read_crash_report"] {
            let reply = try await pair.ana.callTool(tool, on: Self.phone)
            #expect(reply.text == first.text)
        }
        try await pair.ana.endSession(on: Self.phone)
        try await pair.hold(pair.ben, as: Self.ben)
        for tool in ["read_logs", "list_crash_reports", "read_crash_report"] {
            let reply = try await pair.ben.callTool(tool, on: Self.phone)
            #expect(try #require(Double(reply.text)) > #require(Double(first.text)))
        }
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

    @Test func aWithdrawnStartInPreflightKeepsTheExistingCleanupRetry() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        let started = try await ana.callTool("network_start", on: Self.phone)
        try #require(!started.isError && runner.captureID(on: Self.phone) == 1)

        let preflight = runner.delayReply(to: "network_status")
        let start = Task {
            await HostSessionsTests.failure { _ = try await ana.callTool("network_start", on: Self.phone) }
        }
        defer {
            preflight.open()
            start.cancel()
        }
        try await eventually("the second start to wait in preflight") { runner.pausedReply(to: "network_status") }
        try #require(runner.startedCount("network_start") == 1)
        runner.failNextStatus()
        let callDeadline = clock.now.addingTimeInterval(DeviceSessions.handoverWait)
        let ending = Task { await sessions.endAll() }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("endAll to shorten the call wait") {
            await sessions.drains[Self.phone]?.deadline == callDeadline
        }
        clock.advance(by: DeviceSessions.handoverWait + 1)
        let deadline = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the first cleanup to fail and schedule its retry") {
            await sessions.hasRouteRetry(on: Self.phone, at: deadline)
        }
        await ending.value
        let original = try #require(await sessions.failedCleanups[Self.phone])
        let item = try #require(original.cleanups.first)
        try #require(item.kind == "network" && item.retryAt == deadline && item.retries == 0)
        try #require(runner.automaticNetworkCleanups.isEmpty)

        // The next cleanup status also fails, so an early attempt leaves its new ID and deadline visible.
        let reads = runner.startedCount("network_status")
        clock.advance(by: 5)
        runner.failNextStatus()
        preflight.open()
        let withdrawn = await start.value
        try #require(withdrawn?.message == HostClientSession.withdrawn)
        try #require(runner.startedCount("network_start") == 1 && runner.captureID(on: Self.phone) == 1)
        try await HostSessionsTests.eventuallyAsync("the withdrawn call and any cleanup it queued to finish") {
            let noLateCall = await sessions.lateWork[Self.phone] == nil
            let noDrain = await sessions.drains[Self.phone] == nil
            return noLateCall && noDrain
        }
        await assertWaitingForCleanup(pair)
        let retained = await sessions.failedCleanups[Self.phone]
        #expect(runner.startedCount("network_status") == reads, "The withdrawn preflight triggered a cleanup early")
        #expect(retained?.cleanups.first?.id == item.id)
        #expect(retained?.timerID == original.timerID)
        try #require(retained?.timerDeadline == deadline)

        clock.advance(by: deadline.timeIntervalSince(clock.now) - 1)
        #expect(await sessions.failedCleanups[Self.phone]?.cleanups.first?.id == item.id)
        #expect(runner.startedCount("network_status") == reads)
        clock.advance(by: 1)
        let nextDeadline = deadline.addingTimeInterval(2 * DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the scheduled retry to fail and double the backoff") {
            await sessions.failedCleanups[Self.phone]?.timerDeadline == nextDeadline
        }
        let retried = await sessions.failedCleanups[Self.phone]?.cleanups.first
        #expect(retried?.id == item.id && retried?.retries == 1)
        #expect(runner.startedCount("network_status") == reads + 1)
        clock.advance(by: nextDeadline.timeIntervalSince(clock.now))
        try await HostSessionsTests.eventuallyAsync("the retry to clear the original capture") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(runner.automaticNetworkCleanups == [.capture(1)])
        #expect(!runner.capturing(Self.phone))
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test func aLateConfirmedCaptureGetsItsOwnStopAndRetry() async throws {
        try await checkLateConfirmedCapture(macReplacement: false)
    }

    @Test func aMacReplacementSurvivesTheLateConfirmedCapturesStop() async throws {
        try await checkLateConfirmedCapture(macReplacement: true)
    }

    private func checkLateConfirmedCapture(macReplacement: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let sessions = pair.sessions
        let runner = pair.runner
        let ana = pair.ana
        let desktop = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { desktop.close() }
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)

        // The desktop snapshots an empty slot before the laptop leaves a pending route reset.
        let reply = StopGate()
        let dispatch = runner.enqueueStartHang(fails: true, report: true, afterReceiptGate: reply)
        let start = Task {
            await HostSessionsTests.failure { _ = try await desktop.callTool("network_start", on: Self.phone) }
        }
        defer {
            dispatch.open()
            reply.open()
            start.cancel()
        }
        try await eventually("the desktop start to reach the proxy before the reset exists") {
            runner.captureClients.count == 1
        }
        runner.failResets(0, whileStarting: true)
        let failedSetup = try await ana.callTool("network_start", on: Self.phone)
        try #require(failedSetup.isError && runner.routeResetPending && !runner.capturing(Self.phone))
        try #require(runner.captureClients.count == 2)
        try #require(await sessions.state(of: Self.phone)?.sessionID == held)

        // Exercise a receipt already confirmed at withdrawal in the replacement case.
        // In the other case the start does its proxy work during the old reset's backoff.
        runner.failResets(0)
        if macReplacement {
            dispatch.open()
            try await eventually("the desktop capture to be confirmed before handover") {
                runner.confirmedCaptureStartCount == 1
            }
        }
        let statusReads = runner.startedCount("network_status")
        runner.failNextStatus()
        let callDeadline = clock.now.addingTimeInterval(DeviceSessions.handoverWait)
        let ending = Task { await sessions.endAll() }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("endAll to shorten the call wait") {
            await sessions.drains[Self.phone]?.deadline == callDeadline
        }
        clock.advance(by: DeviceSessions.handoverWait + 1)
        await ending.value
        let oldDeadline = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try #require(await sessions.hasRouteRetry(on: Self.phone, at: oldDeadline))
        let oldRetry = try #require(await sessions.failedCleanups[Self.phone]?.timer)
        try #require(await sessions.lateWork[Self.phone]?.calls.count == 1)
        #expect(runner.startedCount("network_status") == statusReads + 1)
        #expect(runner.automaticNetworkCleanups.isEmpty)
        await assertWaitingForCleanup(pair)

        clock.advance(by: 5)
        if !macReplacement {
            dispatch.open()
            try await eventually("the desktop capture to be confirmed during the backoff") {
                runner.confirmedCaptureStartCount == 1
            }
        }
        try #require(runner.captureID(on: Self.phone) == 1 && !runner.routeResetPending)
        let stop = runner.enqueueStopHang(fails: false)
        defer { stop.open() }
        runner.failNextStatus()
        let replyTime = clock.now
        reply.open()
        #expect(await start.value?.code == .failed)

        try await HostSessionsTests.eventuallyAsync("the fresh stop to start or the late call to finish without a drain") {
            if !runner.automaticNetworkCleanups.isEmpty { return true }
            return await sessions.drains[Self.phone] == nil
        }
        try #require(runner.automaticNetworkCleanups == [.capture(1)], "The late capture inherited the old reset's deadline")
        #expect(clock.now == replyTime && replyTime < oldDeadline)
        #expect(runner.captureID(on: Self.phone) == 1)
        #expect(await sessions.lateWork[Self.phone] == nil)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        await assertWaitingForCleanup(pair)
        #expect(await sessions.state(of: Self.phone) == nil)

        let other = "FAKE-IPAD"
        try await pair.hold(pair.ben, as: Self.ben, device: other)
        let sibling = try await pair.ben.callTool("network_status", on: other)
        #expect(!sibling.isError)

        // Pass the old deadline while the exact stop is held. No other stop may run beside it.
        clock.advance(by: oldDeadline.timeIntervalSince(clock.now))
        await oldRetry.value
        #expect(runner.automaticNetworkCleanups == [.capture(1)])
        #expect(runner.maxConcurrentAutomaticStops == 1)
        await assertWaitingForCleanup(pair)

        if macReplacement {
            runner.stopCaptureOnMac(Self.phone)
            runner.startCaptureOnMac(Self.phone)
            try #require(runner.captureID(on: Self.phone) == 2)
            stop.open()
            await sessions.finishShutdowns()
            #expect(runner.captureID(on: Self.phone) == 2)
            #expect(runner.automaticNetworkCleanups == [.capture(1)])
        } else {
            runner.failResets(1)
            stop.open()
            await sessions.finishShutdowns()
            let freshDeadline = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
            let failure = try #require(await sessions.failedCleanups[Self.phone])
            try #require(failure.timerDeadline == freshDeadline)
            #expect(failure.cleanups.count == 1)
            #expect(failure.cleanups.first?.retries == 0)
            #expect(!runner.capturing(Self.phone) && runner.routeResetPending)
            await assertWaitingForCleanup(pair)

            clock.advance(by: DeviceSessions.firstRetry - 1)
            #expect(runner.automaticNetworkCleanups == [.capture(1)])
            await assertWaitingForCleanup(pair)
            let retry = try #require(failure.timer)
            clock.advance(by: 1)
            await retry.value
            await sessions.finishShutdowns()
            #expect(runner.automaticNetworkCleanups == [.capture(1), .routeReset])
            #expect(!runner.capturing(Self.phone))
        }
        #expect(!runner.routeResetPending)
        #expect(runner.maxConcurrentAutomaticStops == 1)
        try #require(await sessions.cleanupRefusal(Self.phone) == nil)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    @Test func overlappingStopsSettleAfterTheLastStatusReply() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        _ = try await ana.callTool("network_start", on: Self.phone)
        var calls: [Task<Void, Never>] = []
        var replies: [StopGate] = []
        defer {
            for gate in replies { gate.open() }
            for call in calls { call.cancel() }
        }
        func stop() -> Task<Void, Never> {
            Task { _ = try? await ana.callTool("network_stop", on: Self.phone) }
        }
        // The first three Stops fail to restore routing. All three
        // status reads sample the same original capture receipt.
        runner.failResets(3)
        for _ in 0..<3 {
            let gate = runner.delayReply(to: "network_status")
            replies.append(gate)
            calls.append(stop())
            try await eventually("a pending status") { gate.isWaiting }
        }
        let last = runner.enqueueStopHang(fails: false)
        defer { last.open() }
        calls.append(stop())
        try await eventually("the final Stop to reach the proxy") { last.isWaiting }
        try #require(runner.routeResetPending)

        runner.failNextStatus()
        let deadline = clock.now.addingTimeInterval(DeviceSessions.handoverWait)
        let ending = Task { await sessions.endAll() }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("endAll to shorten the wait") {
            await sessions.drains[Self.phone]?.deadline == deadline
        }
        clock.advance(by: DeviceSessions.handoverWait + 1)
        let retryAt = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the failed check to arm its retry") {
            await sessions.hasRouteRetry(on: Self.phone, at: retryAt)
        }
        await ending.value
        clock.advance(by: 5)
        replies[0].open()
        await calls[0].value
        // The next two replies each make a fresh observation, still pending.
        for index in 1...2 {
            let gate = runner.delayReply(to: "network_status")
            replies.append(gate)
            replies[index].open()
            try await eventually("a recheck with routing pending") { gate.isWaiting }
        }
        let clean = runner.delayReply(to: "network_status")
        defer { clean.open() }
        runner.loseStopReply()
        last.open()
        try await eventually("the final Stop to restore routing") { clean.isWaiting }
        try #require(!runner.routeResetPending && !runner.capturing(Self.phone))
        replies[3].open()
        await calls[1].value
        let verified = runner.delayReply(to: "network_status")
        defer { verified.open() }
        clean.open()
        try await eventually("a second clean observation") { verified.isWaiting }
        // Publish the last stale pending answer during that clean check.
        replies[4].open()
        await calls[2].value
        await assertWaitingForCleanup(pair)
        verified.open()
        await calls[3].value
        try await HostSessionsTests.eventuallyAsync("the late calls to return") {
            guard await sessions.lateWork[Self.phone] == nil else { return false }
            return await sessions.drains[Self.phone] == nil
        }
        #expect(clock.now < retryAt)
        #expect(await sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(runner.startedCount("network_stop") == 4)
        #expect(runner.automaticNetworkCleanups.isEmpty)
        let reclaimed = try await pair.ben.callTool("network_status", on: Self.phone)
        #expect(!reclaimed.isError)
    }

    private func leavePendingNetworkRoute(in pair: Pair) async throws {
        pair.runner.failResets(0, whileStarting: true)
        let start = try await pair.ana.callTool("network_start", on: Self.phone)
        try #require(start.isError && pair.runner.captureID(on: Self.phone) == nil && pair.runner.routeResetPending)
    }

    private func endAllWithNetworkRetry(
        _ pair: Pair, clock: ManualSessionClock, lateCalls: Int
    ) async throws -> DeviceSessions.FailedCleanup {
        let sessions = pair.sessions
        let callDeadline = clock.now.addingTimeInterval(DeviceSessions.handoverWait)
        let ending = Task { await sessions.endAll() }
        defer { ending.cancel() }
        try await HostSessionsTests.eventuallyAsync("endAll to shorten the call wait") {
            await sessions.drains[Self.phone]?.deadline == callDeadline
        }
        clock.advance(by: DeviceSessions.handoverWait + 1)
        let retryAt = clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the failed cleanup to arm its retry") {
            guard await sessions.hasRouteRetry(on: Self.phone, at: retryAt) else { return false }
            return clock.sleeperCount == 2
        }
        await ending.value
        try #require(await sessions.lateWork[Self.phone]?.calls.count == lateCalls)
        return try #require(await sessions.failedCleanups[Self.phone])
    }

    private func waitForLateNetworkCalls(in pair: Pair) async throws {
        try await HostSessionsTests.eventuallyAsync("the late network calls to return") {
            await pair.sessions.lateWork[Self.phone] == nil
        }
        await pair.sessions.finishShutdowns()
    }

    private func reclaimPhone(_ pair: Pair, after previousHold: UUID, keeping captureID: UInt64? = nil) async throws {
        let reclaimed = try await pair.ben.callTool("network_status", on: Self.phone)
        #expect(!reclaimed.isError)
        let next = try #require(await pair.sessions.state(of: Self.phone))
        #expect(next.holder.person?.memberID == Self.ben.id && next.sessionID != previousHold)
        #expect(pair.runner.captureID(on: Self.phone) == captureID)
    }

    private func reclaimBeforeNetworkRetry(
        _ pair: Pair, clock: ManualSessionClock, retry: DeviceSessions.FailedCleanup, previousHold: UUID,
        keeping captureID: UInt64? = nil, stops: Int, automaticStops: [RemoteToolCall.NetworkCleanup]
    ) async throws {
        let deadline = try #require(retry.timerDeadline)
        let timer = try #require(retry.timer)
        #expect(clock.now < deadline)
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(pair.runner.startedCount("network_stop") == stops)
        #expect(pair.runner.automaticNetworkCleanups == automaticStops)
        #expect(!pair.runner.routeResetPending)
        #expect(pair.runner.captureID(on: Self.phone) == captureID)
        try await reclaimPhone(pair, after: previousHold, keeping: captureID)

        clock.advance(by: deadline.timeIntervalSince(clock.now))
        await timer.value
        await pair.sessions.finishShutdowns()
        #expect(pair.runner.startedCount("network_stop") == stops)
        #expect(pair.runner.automaticNetworkCleanups == automaticStops)
        #expect(pair.runner.captureID(on: Self.phone) == captureID)
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
    }

    private func endCleanNetworkHold(_ pair: Pair, sessionID: UUID) async throws {
        try #require(await pair.sessions.state(of: Self.phone)?.sessionID == sessionID)
        #expect(await !pair.sessions.hasHeldNetworkCleanup(on: Self.phone))
        let reads = pair.runner.startedCount("network_status")
        try await pair.ana.endSession(on: Self.phone)
        #expect(pair.runner.startedCount("network_status") == reads)
    }

    @Test func aSingleLateLostStopRecognizesAMacReplacement() async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await pair.sessions.state(of: Self.phone)?.sessionID)
        let start = try await ana.callTool("network_start", on: Self.phone)
        try #require(!start.isError)
        let originalID = try #require(runner.captureID(on: Self.phone))

        runner.loseStopReply()
        let reply = runner.delayReply(to: "network_stop")
        let stop = Task { _ = try? await ana.callTool("network_stop", on: Self.phone) }
        defer { reply.open(); stop.cancel() }
        try await eventually("the lost Stop reply to wait after restoring routing") { reply.isWaiting }
        try #require(runner.captureID(on: Self.phone) == nil && !runner.routeResetPending)

        runner.failNextStatus()
        let retry = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 1)
        try #require(runner.startedCount("network_stop") == 1 && runner.automaticNetworkCleanups.isEmpty)
        clock.advance(by: 5)
        runner.startCaptureOnMac(Self.phone)
        let replacement = try #require(runner.captureID(on: Self.phone))
        try #require(replacement != originalID && !runner.routeResetPending)
        let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
        #expect(!sibling.isError)
        await assertWaitingForCleanup(pair)

        let reads = runner.startedCount("network_status")
        reply.open()
        await stop.value
        try await waitForLateNetworkCalls(in: pair)
        #expect(runner.startedCount("network_status") > reads, "The lost Stop must observe the Mac capture")
        try await reclaimBeforeNetworkRetry(
            pair, clock: clock, retry: retry, previousHold: held, keeping: replacement, stops: 1, automaticStops: [])
    }

    enum FailedSetupObservation: String, CaseIterable, CustomTestStringConvertible {
        case cleanAfterEnd, cleanWithOpenHold, pending, inconclusive, newRoute

        var testDescription: String { rawValue }
    }

    @Test(arguments: FailedSetupObservation.allCases)
    func overlappingFailedSetupsReconcileTheLastRouteObservation(_ observation: FailedSetupObservation) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        try await leavePendingNetworkRoute(in: pair)

        let firstDispatch = runner.enqueueStartHang(fails: false, report: true)
        let first = Task { try? await ana.callTool("network_start", on: Self.phone) }
        defer { firstDispatch.open(); first.cancel() }
        try await eventually("the first overlapping setup to finish preflight") { firstDispatch.isWaiting }
        let secondLeavesPending = observation == .pending || observation == .newRoute
        // With the same unresolved reset both preflights observe it. With a new
        // reset the second preflight observes a clean route after the first call.
        // Only then does its setup leave a different route to clean for the first time.
        var earlyStatus: StopGate?
        defer { earlyStatus?.open() }
        if observation == .newRoute {
            let early = runner.delayReply(to: "network_status")
            earlyStatus = early
            runner.failSetupAfterRestoringRoute()
            firstDispatch.open()
            try await eventually("the first setup to restore the old route") { early.isWaiting }
            try #require(!runner.routeResetPending)
        }
        let lastDispatch = runner.enqueueStartHang(fails: false, report: true)
        let last = Task { try? await ana.callTool("network_start", on: Self.phone) }
        defer { lastDispatch.open(); last.cancel() }
        try await eventually("the second overlapping setup to finish preflight") { lastDispatch.isWaiting }
        try #require(runner.startedCount("network_start") == 3)
        let firstStatus: StopGate
        if let earlyStatus {
            firstStatus = earlyStatus
        } else {
            firstStatus = runner.delayReply(to: "network_status")
            try #require(runner.routeResetPending)
            if observation == .pending { runner.failSetupAfterRestoringRoute() }
            firstDispatch.open()
        }
        defer { firstStatus.open() }
        try await eventually("the first failed setup to sample the route") { firstStatus.isWaiting }
        try #require(runner.captureID(on: Self.phone) == nil)
        try #require(runner.routeResetPending == !secondLeavesPending)
        if secondLeavesPending {
            runner.failResets(0, whileStarting: true)
        } else {
            runner.failSetupAfterRestoringRoute()
        }
        if observation == .inconclusive { runner.omitRouteStatus(true) }
        let lastReply = runner.delayReply(to: "network_status")
        defer { lastReply.open() }
        lastDispatch.open()
        try await eventually("the second failed setup to sample the route") { lastReply.isWaiting }
        try #require(firstStatus.isWaiting && runner.captureID(on: Self.phone) == nil)
        try #require(runner.routeResetPending == secondLeavesPending)

        var retry: DeviceSessions.FailedCleanup?
        if observation != .cleanWithOpenHold {
            runner.failNextStatus()
            retry = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 2)
            clock.advance(by: 5)
            await assertWaitingForCleanup(pair)
        }
        // The pending control delivers its older clean sample after the newer failure has published.
        let (earlierReply, earlier) = secondLeavesPending ? (lastReply, last) : (firstStatus, first)
        let (laterReply, later) = secondLeavesPending ? (firstStatus, first) : (lastReply, last)
        earlierReply.open()
        let firstResult = await earlier.value
        if observation == .cleanWithOpenHold {
            try #require(firstResult?.isError == true)
        } else {
            try await HostSessionsTests.eventuallyAsync("only the last status reply to remain") {
                await sessions.lateWork[Self.phone]?.calls.count == 1
            }
        }
        try #require(laterReply.isWaiting)
        laterReply.open()
        let lastResult = await later.value

        if observation == .cleanWithOpenHold {
            try #require(lastResult?.isError == true)
            try await endCleanNetworkHold(pair, sessionID: held)
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
            #expect(runner.startedCount("network_stop") == 0)
            #expect(runner.automaticNetworkCleanups.isEmpty)
            try await reclaimPhone(pair, after: held)
            return
        }

        try await waitForLateNetworkCalls(in: pair)
        let original = try #require(retry)
        if observation == .cleanAfterEnd {
            try await reclaimBeforeNetworkRetry(
                pair, clock: clock, retry: original, previousHold: held, stops: 0, automaticStops: [])
            return
        }

        if observation == .newRoute {
            try await reclaimBeforeNetworkRetry(
                pair, clock: clock, retry: original, previousHold: held, stops: 1, automaticStops: [.routeReset])
            return
        }
        let retained = await sessions.failedCleanups[Self.phone]
        let deadline = try #require(original.timerDeadline)
        #expect(clock.now < deadline)
        #expect(retained?.cleanups.count == 1)
        #expect(retained?.cleanups.first?.id == original.cleanups.first?.id)
        #expect(retained?.cleanups.first?.retries == 0)
        #expect(retained?.cleanups.first?.retryAt == deadline)
        #expect(retained?.timerDeadline == deadline && retained?.timerID == original.timerID)
        #expect(retained?.timer != nil && clock.sleeperCount == 1)
        #expect(runner.startedCount("network_stop") == 0)
        #expect(runner.automaticNetworkCleanups.isEmpty)
        #expect(runner.captureID(on: Self.phone) == nil)
        await assertWaitingForCleanup(pair)

        runner.omitRouteStatus(false)
        let timer = try #require(original.timer)
        clock.advance(by: deadline.timeIntervalSince(clock.now))
        await timer.value
        await sessions.finishShutdowns()
        #expect(await sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(runner.startedCount("network_stop") == (observation == .pending ? 1 : 0))
        #expect(runner.automaticNetworkCleanups == (observation == .pending ? [.routeReset] : []))
        #expect(!runner.routeResetPending)
        try await reclaimPhone(pair, after: held)
    }

    @Test(arguments: [false, true])
    func overlappingStartAndStopFollowProxyOrder(startActsLast: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let otherTab = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { otherTab.close() }
        let runner = pair.runner
        let ana = pair.ana
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await pair.sessions.state(of: Self.phone)?.sessionID)
        let seen = HostSessionsTests.Sessions(otherTab)
        otherTab.show([Self.phone])
        try await eventually("the other tab to see the same hold") { seen.holder(of: Self.phone) == .you }
        try #require(await !pair.sessions.hasHeldNetworkCleanup(on: Self.phone))

        let reply = StopGate()
        let dispatch = runner.enqueueStartHang(fails: false, report: true, afterReceiptGate: reply)
        let start = Task { try await ana.callTool("network_start", on: Self.phone) }
        defer { dispatch.open(); reply.open(); start.cancel() }
        try await eventually("Start to finish preflight") { dispatch.isWaiting }

        func stopFromOtherTab() async throws {
            let result = try await otherTab.callTool("network_stop", on: Self.phone)
            try #require(!result.isError)
            try #require(runner.captureID(on: Self.phone) == nil && !runner.routeResetPending)
        }
        if startActsLast { try await stopFromOtherTab() }
        dispatch.open()
        try await eventually("the successful Start to hold its confirmed receipt") { reply.isWaiting }
        let captureID = try #require(runner.captureID(on: Self.phone))
        try #require(runner.confirmedCaptureStartCount == 1)
        if !startActsLast { try await stopFromOtherTab() }
        try #require(reply.isWaiting)
        reply.open()
        let result = try await start.value
        try #require(!result.isError)
        #expect(runner.startedCount("network_stop") == 1)
        #expect(runner.automaticNetworkCleanups.isEmpty)

        if startActsLast {
            #expect(runner.captureID(on: Self.phone) == captureID)
            try #require(await pair.sessions.hasHeldNetworkCleanup(on: Self.phone))
            try await ana.endSession(on: Self.phone)
        } else {
            try await endCleanNetworkHold(pair, sessionID: held)
        }
        #expect(runner.startedCount("network_stop") == (startActsLast ? 2 : 1))
        #expect(runner.automaticNetworkCleanups == (startActsLast ? [.capture(captureID)] : []))
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(!runner.routeResetPending)
        try await reclaimPhone(pair, after: held)
    }

    @Test(arguments: [false, true])
    func aLateFailedSetupReconcilesTheExistingRouteRetry(macReplacement: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        try await leavePendingNetworkRoute(in: pair)

        let dispatch = runner.enqueueStartHang(fails: false, report: true)
        dispatch.open()
        let reply = runner.delayReply(to: "network_start")
        let start = Task { _ = try? await ana.callTool("network_start", on: Self.phone) }
        defer {
            reply.open()
            start.cancel()
        }
        try await eventually("the second failed setup to hold its reply") { reply.isWaiting }
        try #require(runner.startedCount("network_start") == 2)
        try #require(!runner.capturing(Self.phone) && runner.routeResetPending)

        // Keep the next reset failing too, so even an early retry leaves its deadline visible.
        runner.failResets(2)
        let original = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 1)
        let deadline = try #require(original.timerDeadline)
        let item = try #require(original.cleanups.first)
        try #require(item.kind == "network" && item.retryAt == deadline && item.retries == 0)
        try #require(runner.automaticNetworkCleanups == [.routeReset])

        clock.advance(by: 5)
        if macReplacement {
            runner.failResets(0)
            runner.startCaptureOnMac(Self.phone)
            let replacement = try #require(runner.captureID(on: Self.phone))
            try #require(!runner.routeResetPending)
            let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
            #expect(!sibling.isError)
            await assertWaitingForCleanup(pair)
            let reads = runner.startedCount("network_status")
            reply.open()
            await start.value
            try await waitForLateNetworkCalls(in: pair)
            #expect(runner.startedCount("network_status") > reads, "The failed Start must observe the Mac capture")
            try await reclaimBeforeNetworkRetry(
                pair, clock: clock, retry: original, previousHold: held,
                keeping: replacement, stops: 1, automaticStops: [.routeReset])
            return
        }

        reply.open()
        await start.value
        try await waitForLateNetworkCalls(in: pair)
        await assertWaitingForCleanup(pair)
        let retained = await sessions.failedCleanups[Self.phone]
        #expect(runner.startedAutomaticStopCount == 1, "The late failed setup triggered a cleanup early")
        #expect(runner.automaticNetworkCleanups == [.routeReset])
        #expect(retained?.cleanups.count == 1)
        #expect(retained?.cleanups.first?.id == item.id)
        #expect(retained?.cleanups.first?.retries == 0)
        #expect(retained?.timerID == original.timerID)
        try #require(retained?.timerDeadline == deadline)

        let settledReads = runner.startedCount("network_status")
        clock.advance(by: deadline.timeIntervalSince(clock.now) - 1)
        #expect(await sessions.failedCleanups[Self.phone]?.cleanups.first?.id == item.id)
        #expect(await sessions.failedCleanups[Self.phone]?.timerID == original.timerID)
        #expect(runner.startedAutomaticStopCount == 1)
        #expect(runner.startedCount("network_status") == settledReads)
        await assertWaitingForCleanup(pair)

        clock.advance(by: 1)
        let nextDeadline = deadline.addingTimeInterval(2 * DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("the scheduled retry to fail and double the backoff") {
            await sessions.failedCleanups[Self.phone]?.timerDeadline == nextDeadline
        }
        let retried = await sessions.failedCleanups[Self.phone]?.cleanups.first
        #expect(retried?.id == item.id && retried?.retries == 1)
        #expect(runner.startedAutomaticStopCount == 2)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset])
        #expect(runner.routeResetPending)
        await assertWaitingForCleanup(pair)

        let retryReads = runner.startedCount("network_status")
        clock.advance(by: nextDeadline.timeIntervalSince(clock.now) - 1)
        #expect(await sessions.failedCleanups[Self.phone]?.cleanups.first?.id == item.id)
        #expect(await sessions.failedCleanups[Self.phone]?.cleanups.first?.retries == 1)
        #expect(runner.startedAutomaticStopCount == 2)
        #expect(runner.startedCount("network_status") == retryReads)
        await assertWaitingForCleanup(pair)

        clock.advance(by: 1)
        try await HostSessionsTests.eventuallyAsync("the retry to reset the pending route") {
            guard await sessions.cleanupRefusal(Self.phone) == nil else { return false }
            return clock.sleeperCount == 0
        }
        #expect(runner.startedAutomaticStopCount == 3)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset, .routeReset])
        #expect(!runner.capturing(Self.phone))
        #expect(!runner.routeResetPending)
        try await pair.hold(pair.ben, as: Self.ben)
    }

    private func assertRetainedRouteRetry(
        _ pair: Pair, clock: ManualSessionClock, retry: DeviceSessions.FailedCleanup, stops: Int,
        expectPendingRoute: Bool
    ) async throws -> (id: UUID, timerID: UUID, deadline: Date, timer: Task<Void, Never>) {
        let item = try #require(retry.cleanups.first)
        let deadline = try #require(retry.timerDeadline)
        let timerID = try #require(retry.timerID)
        let timer = try #require(retry.timer)
        let retained = await pair.sessions.failedCleanups[Self.phone]
        #expect(clock.now < deadline)
        #expect(retained?.cleanups.count == 1)
        #expect(retained?.cleanups.first?.id == item.id)
        #expect(retained?.cleanups.first?.retries == 0)
        #expect(retained?.cleanups.first?.retryAt == deadline)
        #expect(retained?.timerDeadline == deadline && retained?.timerID == timerID)
        #expect(retained?.timer != nil && clock.sleeperCount == 1)
        #expect(pair.runner.startedCount("network_stop") == stops)
        #expect(pair.runner.automaticNetworkCleanups.isEmpty)
        #expect(pair.runner.captureID(on: Self.phone) == nil)
        #expect(pair.runner.routeResetPending == expectPendingRoute)
        await assertWaitingForCleanup(pair)
        return (item.id, timerID, deadline, timer)
    }

    private func finishRetainedRouteRetry(
        _ pair: Pair, clock: ManualSessionClock,
        retained: (id: UUID, timerID: UUID, deadline: Date, timer: Task<Void, Never>),
        previousHold: UUID, stops: Int, automaticStops: [RemoteToolCall.NetworkCleanup],
        beforeAdvance: () -> Void = {}
    ) async throws {
        let beforeRetryReads = pair.runner.startedCount("network_status")
        clock.advance(by: retained.deadline.timeIntervalSince(clock.now) - 1)
        #expect(await pair.sessions.failedCleanups[Self.phone]?.cleanups.first?.id == retained.id)
        #expect(await pair.sessions.failedCleanups[Self.phone]?.timerID == retained.timerID)
        #expect(pair.runner.startedCount("network_stop") == stops)
        #expect(pair.runner.startedCount("network_status") == beforeRetryReads)
        await assertWaitingForCleanup(pair)

        beforeAdvance()
        clock.advance(by: 1)
        await retained.timer.value
        await pair.sessions.finishShutdowns()
        #expect(await pair.sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(pair.runner.startedCount("network_stop") == stops + automaticStops.count)
        #expect(pair.runner.automaticNetworkCleanups == automaticStops)
        #expect(!pair.runner.routeResetPending)
        try await reclaimPhone(pair, after: previousHold)
    }

    private enum SetupFailure { case reported, withdrawn }

    private static func failedSetup(on browser: RemoteSession) async throws -> SetupFailure {
        do {
            let result = try await browser.callTool("network_start", on: phone)
            try #require(result.isError)
            return .reported
        } catch RemoteSessionError.failed(let error) where error.code == .failed {
            return .withdrawn
        }
    }

    enum PendingPollOutcome: String, CaseIterable, CustomTestStringConvertible {
        case cleanAfterEnd, cleanWithOpenHold, macReplacement, pending, inconclusive, newerFailedStart, newerLiveCapture

        var testDescription: String { rawValue }
    }

    @Test(arguments: ["network_status"], PendingPollOutcome.allCases)
    func aPendingPollDoesNotHideALoneFailedStartsRouteObservation(
        pollTool: String, outcome: PendingPollOutcome
    ) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        let startCapture = try await ana.callTool("network_start", on: Self.phone)
        try #require(!startCapture.isError)
        let originalID = try #require(runner.captureID(on: Self.phone))

        // An explicit stop fails after stopping capture with status unavailable,
        // leaving both the old capture receipt and a possible reset in the owner snapshot.
        runner.failResets(1)
        runner.failNextStatus()
        let failedStop = await HostSessionsTests.failure {
            _ = try await ana.callTool("network_stop", on: Self.phone)
        }
        try #require(failedStop?.code == .failed && failedStop?.message == "The proxy setting could not be restored.")
        try #require(runner.captureID(on: Self.phone) == nil && runner.routeResetPending)
        try #require(runner.startedCount("network_stop") == 1 && runner.automaticNetworkCleanups.isEmpty)
        try #require(await sessions.hasHeldNetworkCleanup(on: Self.phone))

        // Hold an ordinary JSON poll after it samples the pending route.
        let pollGate = runner.delayReply(to: pollTool)
        let poll = Task { try await ana.callTool(pollTool, on: Self.phone, argumentsJSON: #"{"format":"json"}"#) }
        defer { pollGate.open(); poll.cancel() }
        try await eventually("the poll to sample pending routing") { pollGate.isWaiting }

        // A single failed Start samples its post-failure status against the wider snapshot.
        let startDispatch = runner.enqueueStartHang(fails: false, report: true)
        let start = Task { try await Self.failedSetup(on: ana) }
        defer { startDispatch.open(); start.cancel() }
        try await eventually("the failed Start to finish pending preflight") { startDispatch.isWaiting }
        try #require(runner.startedCount("network_start") == 2)

        if outcome == .pending {
            runner.failResets(0, whileStarting: true)
        } else {
            runner.failSetupAfterRestoringRoute()
        }
        if outcome == .inconclusive { runner.omitRouteStatus(true) }
        defer { if outcome == .inconclusive { runner.omitRouteStatus(false) } }
        let startStatus = runner.delayReply(to: "network_status")
        defer { startStatus.open() }
        startDispatch.open()
        try await eventually("the failed Start to sample the route") { startStatus.isWaiting }
        try #require(runner.captureID(on: Self.phone) == nil)
        try #require(runner.routeResetPending == (outcome == .pending))

        // Delivering the earlier pending poll narrows the owner snapshot to route-only
        // with a new snapshot ID while keeping the same change ID.
        pollGate.open()
        let pollResult = try await poll.value
        try #require(!pollResult.isError)
        try #require(pollResult.text.contains(#""capturing":false"#))
        try #require(pollResult.text.contains(#""routeResetPending":true"#))
        try #require(startStatus.isWaiting)
        try #require(await sessions.hasHeldNetworkCleanup(on: Self.phone))

        if outcome == .newerLiveCapture {
            runner.failResets(0)
            let newer = try await ana.callTool("network_start", on: Self.phone)
            try #require(!newer.isError)
            let newerID = try #require(runner.captureID(on: Self.phone))
            try #require(newerID != originalID && !runner.routeResetPending)
            startStatus.open()
            try #require(try await start.value == .reported)
            #expect(await sessions.hasHeldNetworkCleanup(on: Self.phone))
            #expect(runner.captureID(on: Self.phone) == newerID)
            try await ana.endSession(on: Self.phone)
            #expect(runner.startedCount("network_stop") == 2)
            #expect(runner.automaticNetworkCleanups == [.capture(newerID)])
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
            #expect(runner.captureID(on: Self.phone) == nil && !runner.routeResetPending)
            try await reclaimPhone(pair, after: held)
            return
        }

        if outcome == .cleanWithOpenHold {
            startStatus.open()
            try #require(try await start.value == .reported)
            try await endCleanNetworkHold(pair, sessionID: held)
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
            #expect(runner.startedCount("network_stop") == 1)
            #expect(runner.automaticNetworkCleanups.isEmpty)
            #expect(!runner.routeResetPending)
            try await reclaimPhone(pair, after: held)
            return
        }

        if outcome == .newerFailedStart {
            runner.failResets(0, whileStarting: true)
            let newer = try await ana.callTool("network_start", on: Self.phone)
            try #require(newer.isError && runner.captureID(on: Self.phone) == nil && runner.routeResetPending)
        }

        runner.failNextStatus()
        let retry = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 1)
        let item = try #require(retry.cleanups.first)
        let deadline = try #require(retry.timerDeadline)
        try #require(item.kind == "network" && item.retryAt == deadline && item.retries == 0)
        clock.advance(by: 5)
        let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
        #expect(!sibling.isError)
        await assertWaitingForCleanup(pair)

        var replacement: UInt64?
        if outcome == .macReplacement {
            runner.startCaptureOnMac(Self.phone)
            let live = try #require(runner.captureID(on: Self.phone))
            replacement = live
            try #require(replacement != originalID && !runner.routeResetPending)
        }

        startStatus.open()
        try #require(try await start.value == .withdrawn)
        try await waitForLateNetworkCalls(in: pair)

        if outcome == .cleanAfterEnd || outcome == .macReplacement {
            try await reclaimBeforeNetworkRetry(
                pair, clock: clock, retry: retry, previousHold: held,
                keeping: replacement, stops: 1, automaticStops: [])
            return
        }

        let retained = try await assertRetainedRouteRetry(
            pair, clock: clock, retry: retry, stops: 1,
            expectPendingRoute: outcome == .pending || outcome == .newerFailedStart)
        let expectsReset = outcome == .pending || outcome == .newerFailedStart
        try await finishRetainedRouteRetry(
            pair, clock: clock, retained: retained, previousHold: held, stops: 1,
            automaticStops: expectsReset ? [.routeReset] : [],
            beforeAdvance: { if outcome == .inconclusive { runner.omitRouteStatus(false) } })
    }

    enum CleanPollOutcome: String, CaseIterable, CustomTestStringConvertible {
        case openHold, macReplacement, shortenedHandover, newerLiveCapture, pendingAfterCleanPoll, stalePending

        var testDescription: String { rawValue }
    }

    @Test(arguments: ["network_status"], CleanPollOutcome.allCases)
    func aCleanPollAndALoneFailedStartLeaveNoSpuriousCleanup(
        pollTool: String, outcome: CleanPollOutcome
    ) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        try await leavePendingNetworkRoute(in: pair)

        let startDispatch = runner.enqueueStartHang(fails: false, report: true)
        let start = Task { try await Self.failedSetup(on: ana) }
        defer { startDispatch.open(); start.cancel() }
        try await eventually("the failed Start to finish pending preflight") { startDispatch.isWaiting }
        try #require(runner.startedCount("network_start") == 2)

        if outcome == .stalePending {
            runner.failResets(0, whileStarting: true)
        } else {
            runner.failSetupAfterRestoringRoute()
        }
        let startStatus = runner.delayReply(to: "network_status")
        defer { startStatus.open() }
        startDispatch.open()
        try await eventually("the failed Start to sample the route") { startStatus.isWaiting }
        try #require(runner.captureID(on: Self.phone) == nil)
        try #require(runner.routeResetPending == (outcome == .stalePending))
        if outcome == .stalePending {
            runner.startCaptureOnMac(Self.phone)
            runner.stopCaptureOnMac(Self.phone)
            try #require(!runner.routeResetPending)
        }

        // An ordinary JSON poll clears the last owner before Start returns.
        let poll = try await ana.callTool(pollTool, on: Self.phone, argumentsJSON: #"{"format":"json"}"#)
        try #require(!poll.isError)
        try #require(poll.text.contains(#""capturing":false"#))
        try #require(poll.text.contains(#""routeResetPending":false"#))
        try #require(startStatus.isWaiting)
        try #require(await !sessions.hasHeldNetworkCleanup(on: Self.phone))

        if outcome == .shortenedHandover {
            let callDeadline = clock.now.addingTimeInterval(DeviceSessions.handoverWait)
            let ending = Task { await sessions.endAll() }
            defer { ending.cancel() }
            try await HostSessionsTests.eventuallyAsync("endAll to shorten the call wait") {
                await sessions.drains[Self.phone]?.deadline == callDeadline
            }
            clock.advance(by: DeviceSessions.handoverWait + 1)
            try await HostSessionsTests.eventuallyAsync("the late Start to move to lateWork") {
                guard await sessions.lateWork[Self.phone]?.calls.count == 1 else { return false }
                return await sessions.failedCleanups[Self.phone] == nil && clock.sleeperCount == 1
            }
            await ending.value
            clock.advance(by: 5)
            let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
            #expect(!sibling.isError)
            await assertWaitingForCleanup(pair)
            startStatus.open()
            try #require(try await start.value == .withdrawn)
            try await waitForLateNetworkCalls(in: pair)
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
            #expect(runner.startedCount("network_stop") == 0)
            #expect(runner.automaticNetworkCleanups.isEmpty)
            #expect(!runner.routeResetPending)
            try await reclaimPhone(pair, after: held)
            return
        }

        if outcome == .newerLiveCapture {
            runner.failResets(0)
            let newer = try await ana.callTool("network_start", on: Self.phone)
            try #require(!newer.isError)
            let newerID = try #require(runner.captureID(on: Self.phone))
            try #require(!runner.routeResetPending)
            startStatus.open()
            try #require(try await start.value == .reported)
            #expect(await sessions.hasHeldNetworkCleanup(on: Self.phone))
            #expect(runner.captureID(on: Self.phone) == newerID)
            try await ana.endSession(on: Self.phone)
            #expect(runner.startedCount("network_stop") == 1)
            #expect(runner.automaticNetworkCleanups == [.capture(newerID)])
            #expect(await sessions.failedCleanups[Self.phone] == nil)
            #expect(clock.sleeperCount == 0)
            #expect(runner.captureID(on: Self.phone) == nil && !runner.routeResetPending)
            try await reclaimPhone(pair, after: held)
            return
        }

        if outcome == .pendingAfterCleanPoll {
            runner.failResets(0, whileStarting: true)
            let newer = try await ana.callTool("network_start", on: Self.phone)
            try #require(newer.isError && runner.captureID(on: Self.phone) == nil && runner.routeResetPending)
            runner.failNextStatus()
            let retry = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 1)
            let item = try #require(retry.cleanups.first)
            let deadline = try #require(retry.timerDeadline)
            try #require(item.kind == "network" && item.retryAt == deadline && item.retries == 0)
            clock.advance(by: 5)
            let sibling = try await pair.ben.callTool("network_status", on: "FAKE-IPAD")
            #expect(!sibling.isError)
            await assertWaitingForCleanup(pair)
            startStatus.open()
            try #require(try await start.value == .withdrawn)
            try await waitForLateNetworkCalls(in: pair)
            let retained = try await assertRetainedRouteRetry(
                pair, clock: clock, retry: retry, stops: 0, expectPendingRoute: true)
            try await finishRetainedRouteRetry(
                pair, clock: clock, retained: retained, previousHold: held, stops: 0,
                automaticStops: [.routeReset])
            return
        }

        var replacement: UInt64?
        if outcome == .macReplacement {
            runner.startCaptureOnMac(Self.phone)
            let live = try #require(runner.captureID(on: Self.phone))
            replacement = live
            try #require(!runner.routeResetPending)
        }

        startStatus.open()
        try #require(try await start.value == .reported)
        try await endCleanNetworkHold(pair, sessionID: held)
        #expect(await sessions.failedCleanups[Self.phone] == nil)
        #expect(clock.sleeperCount == 0)
        #expect(runner.startedCount("network_stop") == 0)
        #expect(runner.automaticNetworkCleanups.isEmpty)
        #expect(runner.captureID(on: Self.phone) == replacement && !runner.routeResetPending)
        try await reclaimPhone(pair, after: held, keeping: replacement)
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
        let first = Task { try await ben.takeOver(offer) }
        try await HostSessionsTests.eventuallyAsync("Ben to hold the phone") {
            await pair.sessions.state(of: Self.phone)?.holder.person?.memberID == Self.ben.id
        }
        // Past the wait for the cleanup, well before Ana's call has had its time.
        try await eventually("the takeover to wait for the cleanup") { clock.sleeperCount == 2 }
        clock.advance(by: DeviceSessions.handoverWait + 1)
        let refusal = await HostSessionsTests.failure { try await first.value }
        #expect(refusal?.message.contains("being cleaned up") == true, "\(refusal?.message ?? "taken over")")

        let again = Task { try await ben.takeOver(offer) }
        try await eventually("the second takeover to wait for the cleanup") { clock.sleeperCount == 2 }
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

    /// The Unlock keypad is the exception: a Touch ID prompt must not outlive the page it asks for.
    @Test(arguments: [false, true])
    func aKeypadCallEndsWithItsPage(withSessions: Bool) async throws {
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
        defer { loop.cleanUp() }
        let call = Task { try await page.callTool("passcode_keypad", on: Self.phone, argumentsJSON: #"{"action":"saved"}"#) }
        try await eventually("the call to reach the Mac") { runner.started("passcode_keypad") }
        page.close()
        try await eventually("the prompt to go") { runner.finished("passcode_keypad") }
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
        #expect(capture.needsCleanup(Self.phone, for: session))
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

extension SessionHandoverTests {
    enum CleanReply: String, CaseIterable {
        case pendingPreflight, cleanPreflight, stop, lostStop, statusPoll, requestsPoll
    }

    @Test(arguments: [false, true], CleanReply.allCases)
    func aFailedRouteResetKeepsItsRetryAcrossLateSetupReplies(cleanFirst: Bool, reply: CleanReply) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let runner = pair.runner
        let ana = pair.ana
        let sessions = pair.sessions
        try await pair.hold(ana, as: Self.ana)
        try await leavePendingNetworkRoute(in: pair)

        let stopping = reply == .stop || reply == .lostStop
        if reply == .lostStop { runner.loseStopReply() }
        let firstDispatch = stopping ? runner.enqueueStopHang(fails: false) : runner.enqueueStartHang(fails: false, report: true)
        let first = Task { try? await ana.callTool(stopping ? "network_stop" : "network_start", on: Self.phone) }
        defer { firstDispatch.open(); first.cancel() }
        try await eventually("the first operation to reach the proxy") { firstDispatch.isWaiting }

        func restoreRoute() async throws -> StopGate {
            if !stopping { runner.failSetupAfterRestoringRoute() }
            let gate = runner.delayReply(to: reply == .stop ? "network_stop" : "network_status")
            firstDispatch.open()
            try await eventually("the first operation to sample a clean route") { gate.isWaiting }
            return gate
        }
        let early = reply == .cleanPreflight ? try await restoreRoute() : nil
        defer { early?.open() }
        try #require(runner.routeResetPending == (early == nil))
        let secondDispatch = runner.enqueueStartHang(fails: false, report: true)
        let second = Task { try? await ana.callTool("network_start", on: Self.phone) }
        defer { secondDispatch.open(); second.cancel() }
        try await eventually("the second setup to finish preflight") { secondDispatch.isWaiting }

        let cleanReply: StopGate
        if let early { cleanReply = early } else { cleanReply = try await restoreRoute() }
        defer { cleanReply.open() }
        try #require(runner.captureID(on: Self.phone) == nil && !runner.routeResetPending)

        let pollName: String? = switch reply {
        case .statusPoll: "network_status"
        case .requestsPoll: "network_requests"
        default: nil
        }
        let pollGate = pollName.map { runner.delayReply(to: $0) }
        let poll = pollName.map { name in
            Task { _ = try? await ana.callTool(name, on: Self.phone, argumentsJSON: #"{"format":"json"}"#) }
        }
        defer { pollGate?.open(); poll?.cancel() }
        if let pollGate {
            try await eventually("the poll to sample the clean route") { pollGate.isWaiting }
        }

        runner.failResets(0, whileStarting: true)
        let pendingReply = runner.delayReply(to: "network_status")
        defer { pendingReply.open() }
        secondDispatch.open()
        try await eventually("the second failed setup to sample a pending route") { pendingReply.isWaiting }
        try #require(cleanReply.isWaiting && runner.captureID(on: Self.phone) == nil && runner.routeResetPending)

        // The handover and its scheduled retry both fail, making an early attempt visible.
        runner.failResets(2)
        let original = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: poll == nil ? 2 : 3)
        let deadline = try #require(original.timerDeadline)
        let timer = try #require(original.timer)
        let timerID = try #require(original.timerID)
        let item = try #require(original.cleanups.first)
        try #require(item.kind == "network" && item.retries == 0 && item.retryAt == deadline)
        try #require(runner.automaticNetworkCleanups == [.routeReset] && runner.routeResetPending)

        func checkOriginalRetry() async {
            let retained = await sessions.failedCleanups[Self.phone]
            #expect(retained?.cleanups.count == 1)
            #expect(retained?.cleanups.first?.id == item.id, "The failed route reset lost its queue item")
            #expect(retained?.cleanups.first?.retries == item.retries)
            #expect(retained?.cleanups.first?.retryAt == deadline)
            #expect(retained?.timerDeadline == deadline && retained?.timerID == timerID)
            #expect(runner.automaticNetworkCleanups == [.routeReset])
        }

        clock.advance(by: 5)
        if let pollGate, let poll {
            pollGate.open()
            await poll.value
            try await HostSessionsTests.eventuallyAsync("the two setup replies to remain") {
                await sessions.lateWork[Self.phone]?.calls.count == 2
            }
            await checkOriginalRetry()
        }
        let (earlierReply, earlier) = cleanFirst ? (cleanReply, first) : (pendingReply, second)
        let (laterReply, later) = cleanFirst ? (pendingReply, second) : (cleanReply, first)
        earlierReply.open()
        _ = await earlier.value
        try await HostSessionsTests.eventuallyAsync("only the second late reply to remain") {
            await sessions.lateWork[Self.phone]?.calls.count == 1
        }
        try #require(laterReply.isWaiting)
        await checkOriginalRetry()

        laterReply.open()
        _ = await later.value
        try await waitForLateNetworkCalls(in: pair)
        await checkOriginalRetry()

        clock.advance(by: deadline.timeIntervalSince(clock.now) - 1)
        await checkOriginalRetry()
        await assertWaitingForCleanup(pair)

        clock.advance(by: 1)
        await timer.value
        await sessions.finishShutdowns()
        let retried = await sessions.failedCleanups[Self.phone]
        let nextDeadline = deadline.addingTimeInterval(2 * DeviceSessions.firstRetry)
        #expect(retried?.cleanups.count == 1)
        #expect(retried?.cleanups.first?.id == item.id && retried?.cleanups.first?.retries == 1)
        #expect(retried?.cleanups.first?.retryAt == nextDeadline && retried?.timerDeadline == nextDeadline)
        #expect(runner.automaticNetworkCleanups == [.routeReset, .routeReset])
        #expect(runner.routeResetPending)
    }

    @Test(arguments: [false, true])
    func aLateConfirmedStartReconcilesTheLiveCapture(macReplacement: Bool) async throws {
        let clock = ManualSessionClock()
        let pair = try await Pair(clock: clock)
        defer { pair.close() }
        let desktop = try await Pair.browser(of: Self.ana, on: pair.loop)
        defer { desktop.close() }
        let runner = pair.runner
        let sessions = pair.sessions
        try await pair.hold(pair.ana, as: Self.ana)
        let held = try #require(await sessions.state(of: Self.phone)?.sessionID)
        try #require(await !sessions.hasHeldNetworkCleanup(on: Self.phone))

        // The desktop's preflight saw an empty slot. The laptop publishes the reset
        // before the desktop creates a capture and confirms its receipt.
        let reply = StopGate()
        let dispatch = runner.enqueueStartHang(fails: true, report: true, afterReceiptGate: reply)
        let start = Task {
            await HostSessionsTests.failure { _ = try await desktop.callTool("network_start", on: Self.phone) }
        }
        defer { dispatch.open(); reply.open(); start.cancel() }
        try await eventually("the desktop Start to finish preflight") { dispatch.isWaiting }
        try await leavePendingNetworkRoute(in: pair)
        try #require(await sessions.hasHeldNetworkCleanup(on: Self.phone))

        runner.failResets(0)
        dispatch.open()
        try await eventually("the desktop Start to wait with a confirmed receipt") { reply.isWaiting }
        let confirmed = try #require(runner.captureID(on: Self.phone))
        try #require(confirmed == 1 && runner.confirmedCaptureStartCount == 1 && !runner.routeResetPending)

        runner.failNextStatus()
        let original = try await endAllWithNetworkRetry(pair, clock: clock, lateCalls: 1)
        try #require(original.cleanups.count == 1 && runner.startedCount("network_stop") == 0)
        clock.advance(by: 5)
        await assertWaitingForCleanup(pair)

        var replacement: UInt64?
        if macReplacement {
            runner.stopCaptureOnMac(Self.phone)
            runner.startCaptureOnMac(Self.phone)
            let live = try #require(runner.captureID(on: Self.phone))
            replacement = live
            try #require(replacement == 2 && !runner.routeResetPending)
        }
        try #require(reply.isWaiting && runner.captureID(on: Self.phone) == (replacement ?? confirmed))
        let reads = runner.startedCount("network_status")
        reply.open()
        #expect(await start.value?.code == .failed)
        try await waitForLateNetworkCalls(in: pair)
        #expect(runner.startedCount("network_status") > reads, "The late Start must observe the live capture")

        try await reclaimBeforeNetworkRetry(
            pair, clock: clock, retry: original, previousHold: held, keeping: replacement,
            stops: macReplacement ? 0 : 1, automaticStops: macReplacement ? [] : [.capture(confirmed)])
    }
}
