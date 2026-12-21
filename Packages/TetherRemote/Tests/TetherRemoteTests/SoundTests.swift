import AudioToolbox
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost
import TetherRemoteKit

/// A connection whose backlog and clock the test sets.
private final class TestLink: SoundPacketLink {
    let backlog = Mutex(0)
    let sent = Mutex<[SoundPacket]>([])
    var queuedBytes: Int { backlog.withLock { $0 } }
    func send(_ packet: SoundPacket) { sent.withLock { $0.append(packet) } }
    var sequences: [UInt64] { sent.withLock { $0.map(\.sequence) } }
}

private final class TestClock: Sendable {
    let micros = Mutex<UInt64>(1_000_000_000)
    func advance(_ delta: UInt64) { micros.withLock { $0 += delta } }
    var now: UInt64 { micros.withLock { $0 } }
}

private func packet(_ sequence: UInt64, at time: UInt64) -> SoundPacket {
    SoundPacket(deviceId: "FAKE-IPHONE", sequence: sequence, captureTimeUs: time, frames: 960, data: Data(repeating: 1, count: 240))
}

/// The dominant frequency of mono samples (a plain DFT over whole hertz near `around`), and RMS.
private func analyse(_ samples: [Float], rate: Int, around: ClosedRange<Int>) -> (frequency: Int, rms: Float) {
    var best = (frequency: 0, power: 0.0)
    for frequency in around {
        var re = 0.0, im = 0.0
        for (index, sample) in samples.enumerated() {
            let angle = 2 * Double.pi * Double(frequency) * Double(index) / Double(rate)
            re += Double(sample) * cos(angle)
            im -= Double(sample) * sin(angle)
        }
        let power = re * re + im * im
        if power > best.power { best = (frequency, power) }
    }
    let rms = (samples.reduce(0) { $0 + $1 * $1 } / Float(max(samples.count, 1))).squareRoot()
    return (best.frequency, rms)
}

/// Decodes Opus packets with AudioToolbox, as a browser's decoder would, to the left channel.
private func decode(_ packets: [Data]) throws -> [Float] {
    var input = AudioStreamBasicDescription(
        mSampleRate: 48000, mFormatID: kAudioFormatOpus, mFormatFlags: 0, mBytesPerPacket: 0, mFramesPerPacket: 960,
        mBytesPerFrame: 0, mChannelsPerFrame: 2, mBitsPerChannel: 0, mReserved: 0
    )
    var output = OpusSoundEncoder.floatFormat(rate: 48000)
    var converter: AudioConverterRef?
    guard AudioConverterNew(&input, &output, &converter) == noErr, let converter else { throw TestFailure("no Opus decoder") }
    defer { AudioConverterDispose(converter) }
    final class Feed {
        var packets: [Data]
        var current = Data()
        var description = AudioStreamPacketDescription()
        init(_ packets: [Data]) { self.packets = packets }
    }
    var left: [Float] = []
    for packet in packets {
        let feed = Feed([packet])
        var frames: UInt32 = 960
        var pcm = [Float](repeating: 0, count: 960 * 2)
        let status = pcm.withUnsafeMutableBytes { raw -> OSStatus in
            var list = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: 2, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
            return AudioConverterFillComplexBuffer(converter, { _, count, data, descriptions, context in
                let feed = Unmanaged<Feed>.fromOpaque(context!).takeUnretainedValue()
                guard !feed.packets.isEmpty else { count.pointee = 0; return 1 }
                feed.current = feed.packets.removeFirst()
                count.pointee = 1
                feed.description = AudioStreamPacketDescription(mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: UInt32(feed.current.count))
                feed.current.withUnsafeMutableBytes { bytes in
                    data.pointee.mNumberBuffers = 1
                    data.pointee.mBuffers.mDataByteSize = UInt32(bytes.count)
                    data.pointee.mBuffers.mData = bytes.baseAddress
                }
                withUnsafeMutablePointer(to: &feed.description) { descriptions?.pointee = $0 }
                return noErr
            }, Unmanaged.passUnretained(feed).toOpaque(), &frames, &list, nil)
        }
        guard status == noErr || status == 1 else { throw TestFailure("decoding failed: \(status)") }
        for frame in 0..<Int(frames) { left.append(pcm[frame * 2]) }
    }
    return left
}

@Suite("Device sound on the host")
struct SoundGateTests {
    @Test func sendsWhileTheConnectionHasRoom() {
        let link = TestLink(), clock = TestClock()
        let gate = SoundGate(link: link, now: { clock.now })
        for sequence in 0..<3 { gate.offer(packet(UInt64(sequence), at: clock.now)) }
        #expect(link.sequences == [0, 1, 2])
        #expect(gate.counts == .init(sent: 3))
    }

    /// The drop rule: a backed-up connection keeps at most four packets of sound waiting, drops
    /// the oldest first, and drops what would arrive too late; a frame never waits behind it.
    @Test func dropsSoundFirstWhenTheConnectionIsBackedUp() {
        let link = TestLink(), clock = TestClock()
        let gate = SoundGate(link: link, now: { clock.now })
        // Video starts to wait at 256 KiB; sound stops long before.
        link.backlog.withLock { $0 = SoundGate.roomBytes + 1 }
        for sequence in 0..<10 {
            gate.offer(packet(UInt64(sequence), at: clock.now))
            clock.advance(20_000)
        }
        #expect(link.sequences.isEmpty)
        #expect(gate.waiting == SoundGate.capacity)
        #expect(gate.counts.droppedFull == 6)
        // The connection drains: what waits is fresh enough and goes, in order.
        link.backlog.withLock { $0 = 0 }
        gate.pump()
        #expect(link.sequences == [6, 7, 8, 9])
        // Backed up again for longer than the page would wait: the late packets are dropped.
        link.backlog.withLock { $0 = 1 << 20 }
        gate.offer(packet(10, at: clock.now))
        gate.offer(packet(11, at: clock.now))
        clock.advance(SoundGate.maxAge + 1)
        link.backlog.withLock { $0 = 0 }
        gate.offer(packet(12, at: clock.now))
        #expect(link.sequences == [6, 7, 8, 9, 12])
        #expect(gate.counts.droppedLate == 2)
        // What sound may add to the connection, at most, is far below where video waits.
        #expect(SoundGate.roomBytes + SoundGate.capacity * 1500 < 256 * 1024)
    }

    @Test func packetsAreSpacedBySamplesAndCatchUpAfterAGap() {
        var clock = SoundClock()
        let start: UInt64 = 5_000_000
        clock.arrived(frames: 960, rate: 48000, at: start + 20_000)
        #expect(clock.time(of: 0) == start)
        // Arrivals jitter by a few milliseconds: the times stay 20 ms apart.
        clock.arrived(frames: 960, rate: 48000, at: start + 43_000)
        #expect(clock.time(of: 960) == start + 20_000)
        // The device sent nothing for a second: the next samples are stamped when they came.
        clock.arrived(frames: 441, rate: 44100, at: start + 1_050_000)
        #expect(clock.time(of: 960 * 2 + 480) == start + 1_050_000)
        // A burst of half a second arriving at once keeps the spacing.
        for _ in 0..<25 { clock.arrived(frames: 960, rate: 48000, at: start + 1_051_000) }
        #expect(clock.time(of: 960 * 2 + 480 + 960 * 25) == start + 1_050_000 + 500_000)
    }

    @Test(arguments: [(48000, 2), (44100, 1)])
    func encodesOpusThatDecodesToTheSameTone(rate: Int, channels: Int) throws {
        let encoder = try OpusSoundEncoder()
        var packets: [EncodedSound] = []
        // 20 ms at a time for a second, as a capture delivers it.
        let chunk = rate / 50
        for index in 0..<50 {
            let tone = FakeSoundCapture.tone(
                frequency: 880, seconds: 0.02, amplitude: 0.25, sampleRate: rate, channels: channels, startingAt: index * chunk)
            packets += try encoder.encode(tone)
        }
        #expect(packets.count >= 45)
        #expect(packets.allSatisfy { $0.frames == 960 && !$0.data.isEmpty && $0.data.count < 1000 })
        #expect(zip(packets, packets.dropFirst()).allSatisfy { $1.position == $0.position + 960 })
        // At 96 kbit/s a packet of 20 ms is about 240 bytes.
        let bitRate = Double(packets.map(\.data.count).reduce(0, +) * 8) / (Double(packets.count) * 0.02)
        #expect(bitRate < 130_000)
        let decoded = try decode(packets.map(\.data))
        let middle = Array(decoded.dropFirst(4800).prefix(9600))
        let (frequency, rms) = analyse(middle, rate: 48000, around: 860...900)
        #expect(abs(frequency - 880) <= 2)
        // A sine of amplitude 0.25 has an RMS of about 0.177.
        #expect(rms > 0.12 && rms < 0.23)
    }
}

/// The host's sound over loopback: a client that asks, fake captures behind the devices.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct HostSoundTests {
    final class Heard: Sendable {
        let status = Shared<DeviceSoundStatus?>(nil)
        let packets = Shared<[SoundPacket]>([])
        private let tasks: Mutex<[Task<Void, Never>]>

        init(_ core: SessionCore) {
            let status = self.status, packets = self.packets
            tasks = Mutex([
                Task { for await update in core.deviceSound.stream() { status.withLock { $0 = update } } },
                Task { for await packet in core.soundPackets.stream() { packets.withLock { $0.append(packet) } } },
            ])
        }

        deinit { tasks.withLock { $0.forEach { $0.cancel() } } }

        func of(_ deviceID: String) -> SoundStatus? {
            status.withLock { $0?.devices.first { $0.deviceId == deviceID }?.status }
        }
        var enabled: Bool? { status.withLock { $0?.enabled } }
        var count: Int { packets.withLock { $0.count } }
    }

    static let playing = SoundStatus.playing(codec: .opus, sampleRate: 48000, channels: 2)

    @Test func aHostWithSoundOffCapturesNothing() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let heard = Heard(client)
        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("the host to say sound is off") { heard.enabled == false }
        #expect(heard.of("FAKE-IPHONE") == nil)
        #expect(loop.backend.fakeSession(for: DeviceID("FAKE-IPHONE"))?.sound.starts ?? 0 == 0)
    }

    @Test func disabledSoundNeitherTakesADeviceNorRestoresAPreviousListener() async throws {
        let fleet = try await HostSessionsTests.Fleet()
        defer { fleet.loop.server.stop() }
        let (owner, _) = try await fleet.pair("Owner")
        defer { owner.close() }
        let heard = Heard(owner.core)
        owner.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("the host switch") { heard.enabled == false }
        #expect(await fleet.sessions.state(of: "FAKE-IPHONE") == nil)
        owner.show(["FAKE-IPHONE"])
        try await HostSessionsTests.eventuallyAsync("a hold") { await fleet.sessions.state(of: "FAKE-IPHONE") != nil }
        #expect(fleet.loop.backend.fakeSession(for: DeviceID("FAKE-IPHONE")) == nil)
        await fleet.loop.server.setDeviceSound(true)
        try await eventually("sound available") { heard.of("FAKE-IPHONE") == .available }
        owner.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("sound on") { heard.of("FAKE-IPHONE") == Self.playing }
        let capture = try fleet.loop.session().sound
        await fleet.loop.server.setDeviceSound(false)
        try await eventually("the switch to turn off") { heard.enabled == false }
        #expect(!capture.isRunning)
        await fleet.loop.server.setDeviceSound(true)
        try await eventually("a muted simulator with no listener") { heard.of("FAKE-IPHONE") == .available }
        #expect(capture.isMutedOnTheMac)
        capture.play(FakeSoundCapture.tone(frequency: 400, seconds: 0.1))
        try await owner.endSession(on: "FAKE-IPHONE")
        try await eventually("a released simulator") { !capture.isRunning }
        #expect(heard.count == 0)
    }

    @Test func aListenerHearsTheDeviceAndTheCaptureStopsWhenTheyLeave() async throws {
        let loop = try await Loopback(deviceSound: true)
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        let heard = Heard(client)
        client.send(.listen(deviceId: nil))
        try await eventually("the statuses") { heard.of("FAKE-IPHONE") == .available }
        // A real device gives none, and says why.
        if case .unavailable(let reason)? = heard.of("FAKE-PHONE") {
            #expect(reason.contains("real device"))
        }

        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("playing") { heard.of("FAKE-IPHONE") == Self.playing }
        let capture = try loop.session().sound
        #expect(capture.isRunning && capture.isMutedOnTheMac)
        for index in 0..<10 {
            capture.play(FakeSoundCapture.tone(frequency: 440, seconds: 0.02, startingAt: index * 960))
        }
        try await eventually("packets") { heard.count >= 8 }
        let packets = heard.packets.withLock { $0 }
        #expect(packets.allSatisfy { $0.deviceId == "FAKE-IPHONE" && $0.frames == 960 })
        #expect(zip(packets, packets.dropFirst()).allSatisfy { $1.sequence == $0.sequence + 1 })
        // Delivered in a burst, faster than they play: still 20 ms apart.
        #expect(zip(packets, packets.dropFirst()).allSatisfy { $1.captureTimeUs &- $0.captureTimeUs == 20_000 })

        // Listening to nothing stops the capture; the simulator plays on the Mac again.
        client.send(.listen(deviceId: nil))
        try await eventually("the capture to stop") { !capture.isRunning && heard.of("FAKE-IPHONE") == .available }
        #expect(!capture.isMutedOnTheMac)
        #expect(heard.of("FAKE-IPHONE") == .available)

        // A client that goes away stops it too.
        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("listening again") { capture.isRunning }
        client.close(.closedByClient)
        try await eventually("the capture to stop with the client") { !capture.isRunning }
        #expect(capture.starts == 2 && capture.stops == 2)
    }

    @Test func aRefusedPermissionIsToldAndTriedAgainOnTheNextListen() async throws {
        let loop = try await Loopback(deviceSound: true)
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let heard = Heard(client)
        _ = try await loop.registry.session(for: DeviceID("FAKE-IPHONE"))
        let capture = try loop.session().sound
        capture.refuse(.permissionMissing("Allow it in System Settings."))
        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("the refusal") { heard.of("FAKE-IPHONE") == .permissionMissing(reason: "Allow it in System Settings.") }
        #expect(!capture.isRunning)

        capture.refuse(nil)
        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("playing once allowed") { heard.of("FAKE-IPHONE") == Self.playing }

        // The device ending the capture by itself is told, and nothing keeps it muted.
        capture.end(SoundCaptureError.unavailable("The simulator stopped."))
        try await eventually("the end") { heard.of("FAKE-IPHONE") == .unavailable(reason: "The simulator stopped.") }
    }

    @Test func turningTheSwitchOffStopsEveryCapture() async throws {
        let loop = try await Loopback(deviceSound: true)
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let heard = Heard(client)
        client.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("playing") { heard.of("FAKE-IPHONE") == Self.playing }
        await loop.server.setDeviceSound(false)
        let capture = try loop.session().sound
        try await eventually("sound off") { heard.enabled == false }
        #expect(!capture.isRunning)
    }

    /// Under one person per device only the holder hears; a Mac that keeps sessions keeps a held
    /// simulator muted whether or not anyone listens.
    @Test func onlyTheHolderHearsAndAHeldSimulatorStaysMuted() async throws {
        let fleet = try await HostSessionsTests.Fleet(deviceSound: true)
        defer { fleet.loop.server.stop() }
        let (ada, _) = try await fleet.pair("Ada's Browser")
        let (ben, _) = try await fleet.pair("Ben's Browser")
        defer { ada.close(); ben.close() }
        let adaHeard = Heard(ada.core), benHeard = Heard(ben.core)

        // Listening without first opening a device must not take it.
        ada.core.send(.listen(deviceId: "FAKE-IPHONE"))
        _ = try await ada.core.request { .listTools(requestId: $0) }
        #expect(await fleet.sessions.state(of: "FAKE-IPHONE") == nil)
        ada.show(["FAKE-IPHONE"])
        ada.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("Ada to hear it") { adaHeard.of("FAKE-IPHONE") == Self.playing }
        ben.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("Ben to be told it is Ada's") { benHeard.of("FAKE-IPHONE") == .heldByOther }

        let capture = try fleet.loop.session().sound
        capture.play(FakeSoundCapture.tone(frequency: 440, seconds: 0.1))
        try await eventually("Ada's packets") { adaHeard.count >= 4 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(benHeard.count == 0)

        // Ada stops listening but still holds the simulator: it stays muted on the Mac.
        ada.core.send(.listen(deviceId: nil))
        try await eventually("Ada to stop listening") { adaHeard.of("FAKE-IPHONE") == .available }
        #expect(capture.isMutedOnTheMac)
        // Once nobody holds it, it plays on the Mac again.
        let deviceSessions = fleet.sessions
        try await HostSessionsTests.eventuallyAsync("the session to exist") { await deviceSessions.state(of: "FAKE-IPHONE") != nil }
        _ = await deviceSessions.endAll()
        try await eventually("the capture to stop") { !capture.isRunning }
        // The page can retarget before it learns that its session ended.
        ada.core.send(.listen(deviceId: "FAKE-IPHONE"))
        _ = try await ada.core.request { .listTools(requestId: $0) }
        #expect(await deviceSessions.state(of: "FAKE-IPHONE") == nil)
        #expect(!capture.isRunning)
    }

    /// A simulator held while shut down is captured, and so muted on the Mac, once it starts.
    @Test func aSimulatorHeldBeforeItStartsIsMutedOnceItRuns() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        let hub = DeviceSoundHub(registry: registry, enabled: true, keepsHeldSimulatorsMuted: true)
        await hub.hold(["FAKE-IPAD"])
        #expect(await hub.capturing.isEmpty)
        try await registry.boot(DeviceID("FAKE-IPAD"))
        await hub.devicesChanged(await registry.refresh())
        #expect(await hub.capturing == ["FAKE-IPAD"])
        let capture = try #require(backend.fakeSession(for: DeviceID("FAKE-IPAD"))).sound
        #expect(capture.isMutedOnTheMac)
        await hub.hold([])
        #expect(await hub.capturing.isEmpty)
        #expect(!capture.isRunning)
    }

    @Test(arguments: [DeviceKind.simulator, .emulator])
    func aHeldDeviceStartsReopensAndIsErasedWhileListening(_ kind: DeviceKind) async throws {
        let device = DeviceDescriptor(
            id: "HELD", name: "Held Device", kind: kind, platform: kind == .simulator ? .iOS : .android,
            osVersion: "1", modelName: "Test", state: .shutdown, backendID: "fake"
        )
        let fleet = try await HostSessionsTests.Fleet(deviceSound: true, devices: [device])
        let registry = fleet.loop.registry
        defer { fleet.loop.server.stop() }
        let (owner, _) = try await fleet.pair("Owner")
        defer { owner.close() }
        let heard = Heard(owner.core)
        owner.show(["HELD"])
        owner.core.send(.listen(deviceId: nil))
        try await HostSessionsTests.eventuallyAsync("a hold while off") { await fleet.sessions.state(of: "HELD") != nil }
        #expect(fleet.loop.backend.fakeSession(for: device.id) == nil)
        try await registry.boot(device.id)
        try await eventually("the booted device status") { heard.of("HELD") == .available }
        if kind == .simulator {
            try await eventually("a muted simulator before listening") {
                fleet.loop.backend.fakeSession(for: device.id)?.sound.isMutedOnTheMac == true
            }
        } else {
            #expect(fleet.loop.backend.fakeSession(for: device.id) == nil)
        }
        owner.core.send(.listen(deviceId: "HELD"))
        try await eventually("the owner to hear it") { heard.of("HELD") == Self.playing }
        let original = try fleet.loop.session("HELD").sound
        await registry.closeSession(for: device.id)
        try await eventually("a fresh capture without a change of device state") {
            !original.isRunning && fleet.loop.backend.fakeSession(for: device.id)?.sound.isRunning == true
        }
        let reopened = try fleet.loop.session("HELD").sound
        #expect(reopened !== original)
        try await registry.shutdown(device.id)
        try await eventually("no sound while off") { !reopened.isRunning && heard.of("HELD") == nil }
        try await registry.wipeDeviceData(device.id)
        try await registry.boot(device.id)
        try await eventually("the same listener after erase") { heard.of("HELD") == Self.playing }
        let restarted = try fleet.loop.session("HELD").sound
        #expect(restarted !== reopened)
        #expect(restarted.isMutedOnTheMac == (kind == .simulator))
        restarted.play(FakeSoundCapture.tone(frequency: 400, seconds: 0.1))
        try await eventually("packets after boot") { heard.count > 0 }
        try await registry.shutdown(device.id)
        try await registry.boot(device.id)
        try await eventually("a rapid restart with no pause between device updates") {
            !restarted.isRunning && fleet.loop.backend.fakeSession(for: device.id)?.sound.isRunning == true
                && heard.of("HELD") == Self.playing
        }
        let latest = try fleet.loop.session("HELD").sound
        owner.close()
        try await HostSessionsTests.eventuallyAsync("a disconnected listener") {
            await fleet.sessions.state(of: "HELD")?.isWaiting == true
        }
        try await eventually("only the held simulator to keep its capture") { latest.isRunning == (kind == .simulator) }
        fleet.loop.server.stop()
        try await eventually("server stop to remove the tap even in the grace period") { !latest.isRunning }
    }

    @Test func aTakeoverDropsQueuedAndPartialSoundBeforeTheNextHolderListens() async throws {
        let fleet = try await HostSessionsTests.Fleet(deviceSound: true)
        defer { fleet.loop.server.stop() }
        let (first, _) = try await fleet.pair("First")
        let (second, _) = try await fleet.pair("Second")
        defer { first.close(); second.close() }
        let before = Heard(first.core), after = Heard(second.core)
        first.show(["FAKE-IPHONE"])
        first.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("the first listener") { before.of("FAKE-IPHONE") == Self.playing }
        let capture = try fleet.loop.session().sound
        capture.play(FakeSoundCapture.tone(frequency: 400, seconds: 0.01))
        first.show([])
        try await HostSessionsTests.eventuallyAsync("the device to wait") {
            await fleet.sessions.state(of: "FAKE-IPHONE")?.isWaiting == true
        }
        try await eventually("the takeover offer") { second.takeoverOffer(for: "FAKE-IPHONE") != nil }
        let offer = try #require(second.takeoverOffer(for: "FAKE-IPHONE"))
        try await second.takeOver(offer)
        capture.play(FakeSoundCapture.tone(frequency: 400, seconds: 0.1))
        second.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("only the new holder to hear it") {
            before.of("FAKE-IPHONE") == .heldByOther && after.of("FAKE-IPHONE") == Self.playing
        }
        capture.play(FakeSoundCapture.tone(frequency: 800, seconds: 0.01))
        second.core.send(.listen(deviceId: nil))
        try await eventually("the partial packet to be discarded") { after.of("FAKE-IPHONE") == .available }
        #expect(after.count == 0)
        second.core.send(.listen(deviceId: "FAKE-IPHONE"))
        try await eventually("the second listener to resume") { after.of("FAKE-IPHONE") == Self.playing }
        capture.play(FakeSoundCapture.tone(frequency: 800, seconds: 0.1))
        try await eventually("the new holder's packets") { after.count > 0 }
        #expect(before.count == 0)
        #expect(capture.starts == 1 && capture.isMutedOnTheMac)
        try await second.endSession(on: "FAKE-IPHONE")
        try await eventually("an active listener to lose the capture with the hold") { !capture.isRunning }
    }

    @Test(arguments: ["leave", "disconnect", "disable"])
    func aLateStartCannotRestoreAnOldSubscription(_ action: String) async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let hub = DeviceSoundHub(registry: registry, enabled: true, keepsHeldSimulatorsMuted: false)
        await hub.devicesChanged(await registry.refresh())
        let device = DeviceID("FAKE-IPHONE")
        _ = try await registry.session(for: device)
        let capture = try #require(backend.fakeSession(for: device)).sound
        let pause = AsyncStream<Void>.makeStream()
        defer { pause.continuation.finish() }
        capture.beforeStart { for await _ in pause.stream { break } }
        let client = UUID(), link = TestLink()
        await hub.register(client, gate: SoundGate(link: link), changed: {})
        let start = Task { await hub.listen(client, to: device.rawValue) }
        try await eventually("the delayed start") { capture.starts == 1 }
        switch action {
        case "leave": await hub.listen(client, to: nil)
        case "disconnect": await hub.unregister(client)
        default: await hub.setEnabled(false)
        }
        _ = await start.value
        #expect(await hub.listening(client) == nil)
        #expect(await hub.capturing.isEmpty)
        #expect(!capture.isRunning && capture.stops == 1)
        capture.play(FakeSoundCapture.tone(frequency: 400, seconds: 0.1))
        #expect(link.sequences.isEmpty)
    }
}
