import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherAndroid

/// An emulator's sound over gRPC `streamAudio`: the request and packets as the SDK's
/// `emulator_controller.proto` lays them out, and a capture over a stand-in stream.
@Suite("Emulator sound")
struct AndroidSoundTests {
    @Test(.enabled(if: ProcessInfo.processInfo.environment["TETHER_MICROPHONE_LIVE_TESTS"] == "1"))
    func sendsATestToneOnADedicatedEmulatorStream() async throws {
        let environment = ProcessInfo.processInfo.environment
        let name = try #require(environment["TETHER_EMULATOR_AVD"])
        let port = try #require(environment["TETHER_EMULATOR_GRPC_PORT"].flatMap(Int.init))
        try #require(name.hasPrefix("TetherTest-") && environment["TETHER_SIM_HELD"] == "1")
        let running = try #require(AndroidSDK.runningEmulators().first { $0.avdName == name && $0.grpcPort == port })
        try #require(await AndroidBackend.hasFinishedBooting(running))
        let backend = AndroidBackend()
        let session = try await backend.openAndroidSession(for: DeviceID(name))
        defer { Task { await session.invalidate() } }
        try #require(session.supportsMicrophone)
        let sink = try await session.openMicrophone()
        defer { sink.stop() }
        var tone = Data()
        for index in 0..<MicrophonePCM.frames {
            let value = sin(Double(index) * .pi * 2 / 48) * 16000
            withUnsafeBytes(of: Int16(value).littleEndian) { tone.append(contentsOf: $0) }
        }
        let first = ContinuousClock.now
        async let screenshot = session.screenshot()
        for index in 0..<150 {
            try await Task.sleep(until: first + .milliseconds(index * 20), clock: .continuous)
            try #require(sink.offer(tone))
        }
        _ = try await screenshot
        sink.stop()
        #expect(!sink.offer(tone))
        #expect(session.supportsMicrophone)
    }

    @Test func microphoneUsesRealtimeMonoPCM() throws {
        let data = Data(repeating: 127, count: 1920)
        let message = EmulatorMicrophone.packet(data)
        let format = try #require(ProtoReader.bytes(message, field: 1))
        #expect(ProtoReader.varint(format, field: 4) == 1)
        let decoded = try #require(EmulatorController.audioPacket(message))
        #expect(decoded.channels == 1)
        #expect(decoded.sampleRate == 48_000)
        #expect(decoded.timestamp > 0)
        #expect(decoded.samples == data)
    }

    @Test func microphoneHonorsBothWindowsAndResizingInFlight() {
        var window = GRPCUploadWindow()
        func consume(_ count: Int) -> Bool { window.consume(count) }
        #expect(consume(65535))
        #expect(!consume(1))
        window.update(streamID: 0, credit: 4000)
        window.update(streamID: 3, credit: 4000)
        #expect(!consume(1))
        window.resize(3000)
        window.update(streamID: 1, credit: 65535)
        #expect(!consume(3001))
        #expect(consume(3000))
        window.resize(8000)
        #expect(!consume(1001))
        #expect(consume(1000))
    }

    @Test func theRequestAsksForStereoSixteenBitSamples() {
        let request = EmulatorController.audioFormatRequest(sampleRate: 48000, stereo: true)
        #expect(ProtoReader.varint(request, field: 1) == 48000)
        #expect(ProtoReader.varint(request, field: 2) == 1)
        #expect(ProtoReader.varint(request, field: 3) == 1)
        // Mono is proto3's default, so it is left out.
        #expect(ProtoReader.varint(EmulatorController.audioFormatRequest(sampleRate: 44100, stereo: false), field: 2) == nil)
    }

    @Test func aPacketIsReadWithItsFormatAndTime() throws {
        var format = ProtoWriter()
        format.varint(1, 48000)
        format.varint(2, 1)
        format.varint(3, 1)
        var message = ProtoWriter()
        message.bytes(1, format.data)
        message.varint(2, 1_800_000_000_000_000)
        message.bytes(3, Data([0x00, 0x40, 0x00, 0xC0]))
        let packet = try #require(EmulatorController.audioPacket(message.data))
        #expect(packet == EmulatorAudioPacket(
            timestamp: 1_800_000_000_000_000, sampleRate: 48000, channels: 2, samples: Data([0x00, 0x40, 0x00, 0xC0])
        ))
        let samples = SoundSamples(int16LittleEndian: packet.samples, sampleRate: 48000, channels: 2)
        #expect(samples.samples == [0.5, -0.5])
        #expect(samples.frames == 1)
        // Eight-bit samples are never asked for and are not read.
        var eightBit = ProtoWriter()
        eightBit.bytes(1, Data())
        #expect(EmulatorController.audioPacket(eightBit.data) == nil)
    }

    @Test func aCaptureDeliversUntilStoppedAndTellsOnlyAnEndItDidNotAskFor() async throws {
        let source = FakeAudioStream()
        let capture = EmulatorSoundCapture(source: source)
        #expect(!capture.mutesTheMac)
        let delivered = Mutex<[SoundSamples]>([])
        let ends = Mutex(0)
        try await capture.start(deliver: { samples in delivered.withLock { $0.append(samples) } },
                                ended: { _ in ends.withLock { $0 += 1 } })
        #expect(source.asked == [.init(sampleRate: 48000, stereo: true)])
        source.send(Data([0x00, 0x40, 0x00, 0x40]))
        // An empty packet carries nothing to play.
        source.send(Data())
        #expect(delivered.withLock { $0.map(\.samples) } == [[0.5, 0.5]])
        await capture.stop()
        #expect(source.cancelled == [1])
        let stale = source.callbacks
        source.send(Data([0x00, 0x40, 0x00, 0x40]))
        #expect(delivered.withLock { $0.count } == 1)
        source.end(nil)
        #expect(ends.withLock { $0 } == 0)

        // The emulator ending the stream by itself is reported, once.
        try await capture.start(deliver: { samples in delivered.withLock { $0.append(samples) } },
                                ended: { _ in ends.withLock { $0 += 1 } })
        stale.packet?(EmulatorAudioPacket(timestamp: 0, sampleRate: 48000, channels: 2, samples: Data([0, 0, 0, 0])))
        stale.end?(nil)
        #expect(ends.withLock { $0 } == 0)
        #expect(delivered.withLock { $0.count } == 1)
        source.send(Data([0x00, 0x40, 0x00, 0x40]))
        #expect(delivered.withLock { $0.count } == 2)
        source.end(DeviceError.operationFailed("gone"))
        source.end(nil)
        #expect(ends.withLock { $0 } == 1)
        await capture.stop()
        #expect(source.cancelled == [1])
    }
}

private final class FakeAudioStream: EmulatorAudioStreaming {
    struct Asked: Equatable { var sampleRate: Int; var stereo: Bool }
    private struct State {
        var asked: [Asked] = []
        var cancelled: [UInt32] = []
        var next: UInt32 = 1
        var onPacket: (@Sendable (EmulatorAudioPacket) -> Void)?
        var onEnd: (@Sendable ((any Error)?) -> Void)?
    }
    private let state = Mutex(State())
    var asked: [Asked] { state.withLock { $0.asked } }
    var cancelled: [UInt32] { state.withLock { $0.cancelled } }
    var callbacks: (packet: (@Sendable (EmulatorAudioPacket) -> Void)?, end: (@Sendable ((any Error)?) -> Void)?) {
        state.withLock { ($0.onPacket, $0.onEnd) }
    }

    func streamAudio(
        sampleRate: Int, stereo: Bool,
        onPacket: @escaping @Sendable (EmulatorAudioPacket) -> Void,
        onEnd: @escaping @Sendable ((any Error)?) -> Void
    ) throws -> UInt32 {
        state.withLock { state in
            state.asked.append(Asked(sampleRate: sampleRate, stereo: stereo))
            state.onPacket = onPacket
            state.onEnd = onEnd
            defer { state.next += 1 }
            return state.next
        }
    }

    func cancelAudio(_ streamID: UInt32) {
        state.withLock { $0.cancelled.append(streamID) }
    }

    func send(_ samples: Data) {
        state.withLock { $0.onPacket }?(EmulatorAudioPacket(timestamp: 0, sampleRate: 48000, channels: 2, samples: samples))
    }

    func end(_ error: (any Error)?) {
        state.withLock { $0.onEnd }?(error)
    }
}
