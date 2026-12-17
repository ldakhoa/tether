import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

@Suite("Android display recovery")
struct AndroidDisplayTests {
    @Test func automaticBackendIsTheDefaultAndExplicitValuesAreValidated() throws {
        typealias Backend = AndroidSession.EmulatorBackend
        #expect(try Backend(setting: nil) == .automatic)
        #expect(try Backend(setting: " \t\n") == .automatic)
        #expect(try Backend(setting: "auto") == .automatic)
        #expect(try Backend(setting: " GRPC ") == .grpc)
        #expect(try Backend(setting: "Agent") == .agent)
        for invalid in ["grcp", "grpc agent", "agent,auto", "poll", "1"] {
            #expect(throws: DeviceError.self) { try Backend(setting: invalid) }
        }
    }

    private final class Client: AndroidDisplayClient {
        struct Call: Sendable {
            let id: UInt32
            let request: Data
            let message: @Sendable (Data) -> Void
            let end: @Sendable () -> Void

            var usesMMAP: Bool { ProtoReader.bytes(request, field: 6) != nil }
        }

        struct Retry: Sendable {
            let delay: TimeInterval
            let run: @Sendable () -> Void
        }

        struct State {
            var closed = false
            var calls: [Call] = []
            var cancelled: [UInt32] = []
            var retries: [Retry] = []
            var beforeReturn: (@Sendable (Call) throws -> Void)?
        }

        let state = Mutex(State())
        var calls: [Call] { state.withLock { $0.calls } }
        var cancelled: [UInt32] { state.withLock { $0.cancelled } }
        var retries: [Retry] { state.withLock { $0.retries } }
        var isClosed: Bool { state.withLock { $0.closed } }

        func makeDisplay(transport: EmulatorTransport = .mmap) throws -> AndroidDisplay {
            try AndroidDisplay(
                client: self, pixelSize: CGSize(width: 2, height: 2), scale: 1, displayID: 1,
                transport: transport, scheduleRetry: { [self] delay, run in
                    state.withLock { $0.retries.append(Retry(delay: delay, run: run)) }
                })
        }

        func streamScreenshots(
            _ request: Data,
            onMessage: @escaping @Sendable (Data) -> Void,
            onEnd: @escaping @Sendable () -> Void
        ) throws -> UInt32 {
            let (call, beforeReturn) = state.withLock { state in
                let id = UInt32(state.calls.count * 2 + 1)
                let call = Call(id: id, request: request, message: onMessage, end: onEnd)
                state.calls.append(call)
                defer { state.beforeReturn = nil }
                return (call, state.beforeReturn)
            }
            try beforeReturn?(call)
            return call.id
        }

        func cancel(_ streamID: UInt32) {
            let call = state.withLock { state in
                state.cancelled.append(streamID)
                return state.calls.first { $0.id == streamID }
            }
            call?.end()
        }
    }

    private static func frame(inline: Bool = true) -> Data {
        var message = ProtoWriter()
        message.varint(2, 2)
        message.varint(3, 2)
        if inline { message.bytes(4, Data(repeating: 127, count: 16)) }
        return message.data
    }

    @Test func silentStreamIsNotReplacedAndInvalidatingTwiceCancelsOnce() throws {
        let client = Client()
        let display = try client.makeDisplay()
        try display.start()
        try display.start()
        #expect(client.calls.count == 1)
        #expect(client.retries.isEmpty)
        let call = try #require(client.calls.first)
        display.invalidate()
        display.invalidate()
        call.message(Self.frame())
        try display.start()
        #expect(display.latestFrame == nil)
        #expect(client.cancelled == [call.id])
        #expect(client.calls.count == 1)
        #expect(client.retries.isEmpty)
    }

    @Test func fallbackBeforeReturningAnIDCannotOverwriteItsReplacement() throws {
        let client = Client()
        let display = try client.makeDisplay()
        client.state.withLock { state in
            state.beforeReturn = { [weak client] call in
                call.end()
                client?.retries.first?.run()
            }
        }
        try display.start()
        try #require(client.calls.count == 2)
        #expect(client.calls.map(\.usesMMAP) == [true, false])
        #expect(client.retries.map(\.delay) == [0])
        let first = client.calls[0]
        let second = client.calls[1]
        #expect(ProtoReader.varint(second.request, field: 5) == 1)
        first.message(Self.frame())
        second.message(Self.frame(inline: false))
        #expect(display.latestFrame == nil)
        second.message(Self.frame())
        #expect(display.latestFrame?.sequence == 1)
        first.end()
        client.retries.first?.run()
        #expect(client.calls.count == 2)
        #expect(client.retries.count == 1)
        display.invalidate()
        #expect(client.cancelled == [second.id])
    }

    @Test func invalidationDuringStartCancelsTheLateID() throws {
        let client = Client()
        let display = try client.makeDisplay()
        client.state.withLock { $0.beforeReturn = { _ in display.invalidate() } }
        try display.start()
        #expect(client.cancelled == [1])
        #expect(client.retries.isEmpty)
    }

    @Test(arguments: [true, false])
    func invalidationPreventsBothImmediateAndDelayedRestarts(immediate: Bool) throws {
        let client = Client()
        let display = try client.makeDisplay()
        try display.start()
        let call = try #require(client.calls.first)
        if !immediate { call.message(Self.frame(inline: false)) }
        call.end()
        call.end()
        #expect(client.retries.map(\.delay) == [immediate ? 0 : 0.5])
        display.invalidate()
        client.retries.first?.run()
        #expect(client.calls.count == 1)
        #expect(client.cancelled.isEmpty)
    }

    @Test func resumedFramesKeepTheirSequenceAndSharedMemory() throws {
        let client = Client()
        let display = try client.makeDisplay()
        defer { display.invalidate() }
        try display.start()
        let first = try #require(client.calls.first)
        first.message(Self.frame(inline: false))
        #expect(display.isUsingMMAP)
        first.end()
        let retry = try #require(client.retries.first)
        #expect(retry.delay == 0.5)
        retry.run()
        let second = try #require(client.calls.last)
        #expect(second.id != first.id)
        #expect(second.request == first.request)
        second.message(Self.frame(inline: false))
        first.message(Self.frame())
        #expect(display.latestFrame?.sequence == 2)
        #expect(display.isUsingMMAP)
    }

    @Test func packetStreamRetriesWithoutSwitchingToSharedMemory() throws {
        let client = Client()
        let display = try client.makeDisplay(transport: .packet)
        defer { display.invalidate() }
        try display.start()
        let first = try #require(client.calls.first)
        first.end()
        let retry = try #require(client.retries.first)
        #expect(retry.delay == 0.5)
        retry.run()
        #expect(client.calls.map(\.usesMMAP) == [false, false])
        first.message(Self.frame())
        #expect(display.latestFrame == nil)
        client.calls.last?.message(Self.frame())
        #expect(display.latestFrame?.sequence == 1)
    }

    @Test func emptyStreamsBackOffAndSuccessResetsTheDelay() throws {
        let client = Client()
        let display = try client.makeDisplay()
        defer { display.invalidate() }
        try display.start()
        for delay in [0, 0.5, 1, 2, 4, 4] {
            client.calls.last?.end()
            let retry = try #require(client.retries.last)
            #expect(retry.delay == delay)
            retry.run()
        }
        client.calls.last?.message(Self.frame())
        client.calls.last?.end()
        #expect(client.retries.last?.delay == 0.5)
        #expect(client.calls.dropFirst().allSatisfy { !$0.usesMMAP })
    }

    @Test(arguments: [true, false])
    func closedConnectionDoesNotRestart(closedBeforeEnd: Bool) throws {
        let client = Client()
        let display = try client.makeDisplay()
        defer { display.invalidate() }
        try display.start()
        if closedBeforeEnd { client.state.withLock { $0.closed = true } }
        client.calls.first?.end()
        #expect(client.retries.count == (closedBeforeEnd ? 0 : 1))
        client.state.withLock { $0.closed = true }
        client.retries.first?.run()
        #expect(client.calls.count == 1)
    }

    @Test func startFailureIsReportedButAFailedRestartCanRetry() throws {
        let client = Client()
        let display = try client.makeDisplay()
        defer { display.invalidate() }
        client.state.withLock { $0.beforeReturn = { _ in throw DeviceError.operationFailed("start") } }
        #expect(throws: DeviceError.self) { try display.start() }
        #expect(client.retries.isEmpty)
        try display.start()
        client.calls.last?.end()
        client.state.withLock { $0.beforeReturn = { _ in throw DeviceError.operationFailed("retry") } }
        client.retries.first?.run()
        #expect(client.retries.map(\.delay) == [0, 0.5])
        client.retries.last?.run()
        client.calls.last?.message(Self.frame())
        #expect(display.latestFrame?.sequence == 1)
    }

    @Test func malformedFramesDoNotCountAsSharedMemorySupport() throws {
        let client = Client()
        let display = try client.makeDisplay()
        defer { display.invalidate() }
        try display.start()
        let call = try #require(client.calls.first)
        var truncated = Data([0x22])
        ProtoWriter.appendVarint(UInt64.max, to: &truncated)
        call.message(truncated)
        var oversized = ProtoWriter()
        oversized.varint(2, .max)
        oversized.varint(3, .max)
        oversized.varint(5, .max)
        call.message(oversized.data)
        var partial = ProtoWriter()
        partial.varint(2, 2)
        partial.varint(3, 2)
        partial.bytes(4, Data([1]))
        call.message(partial.data)
        #expect(display.latestFrame == nil)
        call.end()
        #expect(client.retries.map(\.delay) == [0])
    }
}

@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["TETHER_ANDROID_DISPLAY_LIVE_TESTS"] == "1"))
struct AndroidDisplayLiveTests {
    private final class Probe: AndroidDisplayClient {
        let client: GRPCClient
        let current = Mutex<UInt32?>(nil)
        var isClosed: Bool { client.isClosed }

        init(client: GRPCClient) {
            self.client = client
        }

        func streamScreenshots(
            _ request: Data,
            onMessage: @escaping @Sendable (Data) -> Void,
            onEnd: @escaping @Sendable () -> Void
        ) throws -> UInt32 {
            let streamID = try client.streamScreenshots(request, onMessage: onMessage, onEnd: onEnd)
            current.withLock { $0 = max($0 ?? 0, streamID) }
            return streamID
        }

        func cancel(_ streamID: UInt32) { client.cancel(streamID) }
    }

    private func readyEmulator() async throws -> RunningEmulator {
        let environment = ProcessInfo.processInfo.environment
        let name = try #require(environment["TETHER_EMULATOR_AVD"])
        let port = try #require(environment["TETHER_EMULATOR_GRPC_PORT"].flatMap(Int.init))
        try #require(name.hasPrefix("TetherTest-") && environment["TETHER_SIM_HELD"] == "1")
        let deadline = ContinuousClock.now + .seconds(120)
        var running: RunningEmulator?
        while ContinuousClock.now < deadline {
            if let emulator = AndroidSDK.runningEmulators().first(where: { $0.avdName == name && $0.grpcPort == port }),
                await AndroidBackend.hasFinishedBooting(emulator)
            {
                running = emulator
                break
            }
            try await Task.sleep(for: .seconds(1))
        }
        return try #require(running)
    }

    @Test func framesResumeAfterResettingOnlyTheScreenStream() async throws {
        let emulator = try await readyEmulator()
        let port = try #require(emulator.grpcPort)
        let client = try GRPCClient(port: port, bearerToken: emulator.grpcToken)
        defer { client.close() }
        let probe = Probe(client: client)
        let display = try AndroidDisplay(client: probe, pixelSize: CGSize(width: 2, height: 2), scale: 1)
        defer { display.invalidate() }
        try display.start()
        for _ in 0..<2 {
            let firstFrameDeadline = ContinuousClock.now + .seconds(10)
            while display.latestFrame == nil, ContinuousClock.now < firstFrameDeadline {
                try await Task.sleep(for: .milliseconds(50))
            }
            let streamID = try #require(probe.current.withLock { $0 })
            let frame = try #require(display.latestFrame)
            probe.cancel(streamID)
            let sequence = display.latestFrame?.sequence
            let retryDeadline = ContinuousClock.now + .seconds(10)
            while (probe.current.withLock { $0 } == streamID || display.latestFrame?.sequence == sequence),
                ContinuousClock.now < retryDeadline
            {
                try await Task.sleep(for: .milliseconds(50))
            }
            try #require(probe.current.withLock { $0 } != streamID)
            try #require(display.latestFrame?.sequence != sequence)
            #expect(display.latestFrame?.pixelSize == frame.pixelSize)
        }
        #expect(!probe.isClosed)
    }

    @Test func forcedBackendsUseTheRequestedTransportAndReleaseTheDisplay() async throws {
        let emulator = try await readyEmulator()
        let device = DeviceDescriptor(
            id: DeviceID(emulator.avdName), name: "Test emulator", kind: .emulator, platform: .android,
            osVersion: "", modelName: "Android Emulator", state: .booted, backendID: AndroidBackend.backendID)
        var withoutGRPC = emulator
        withoutGRPC.grpcPort = nil
        await #expect(throws: DeviceError.self) {
            try await AndroidSession.open(device: device, emulator: withoutGRPC, backend: .grpc)
        }
        for backend in [AndroidSession.EmulatorBackend.grpc, .agent, .automatic] {
            let session = try await AndroidSession.open(device: device, emulator: emulator, backend: backend)
            do {
                let display = try #require(session.display)
                let deadline = ContinuousClock.now + .seconds(10)
                while display.latestFrame == nil, ContinuousClock.now < deadline {
                    try await Task.sleep(for: .milliseconds(50))
                }
                let frame = try #require(display.latestFrame)
                #expect(frame.pixelSize == display.info.pixelSize)
                #expect((session.agent != nil) == (backend == .agent))
                #expect((session.streamingDisplay != nil) == (backend != .agent))
                #expect((session.soundUnavailable == nil) == (backend != .agent))
                #expect((session.clipboardUnavailable == nil) == (backend != .agent))
                #expect((session.snapshotsUnsupportedReason == nil) == (backend != .agent))
            } catch {
                await session.invalidate()
                throw error
            }
            await session.invalidate()
            #expect(session.display == nil)
            #expect(session.agent?.isClosed != false)
        }
    }
}
