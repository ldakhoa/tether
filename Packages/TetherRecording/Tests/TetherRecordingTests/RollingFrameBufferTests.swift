import Foundation
import IOSurface
import Synchronization
import TetherCore
import Testing

@testable import TetherRecording

@Suite("Rolling frame buffer")
struct RollingFrameBufferTests {
    @Test("options have documented defaults and reject each out-of-range value")
    func options() throws {
        let defaults = try RollingBufferOptions()
        #expect(defaults == .defaults)
        #expect(defaults.windowSeconds == 20 && defaults.fps == 4 && defaults.maxLongEdge == 640)
        #expect(defaults.jpegQuality == 0.6 && defaults.maxBytes == 24 * 1024 * 1024)
        _ = try RollingBufferOptions(windowSeconds: 1, fps: 1, maxLongEdge: 64, jpegQuality: 0.1, maxBytes: 1_048_576)
        _ = try RollingBufferOptions(windowSeconds: 60, fps: 10, maxLongEdge: 1280, jpegQuality: 0.95, maxBytes: 67_108_864)
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(windowSeconds: 0.99) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(windowSeconds: .infinity) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(fps: 0) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(fps: 11) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(maxLongEdge: 63) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(maxLongEdge: 1281) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(jpegQuality: .nan) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(jpegQuality: 0.96) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(maxBytes: 1_048_575) }
        #expect(throws: RollingBufferError.self) { try RollingBufferOptions(maxBytes: 67_108_865) }
        #expect(try JSONDecoder().decode(RollingBufferOptions.self, from: JSONEncoder().encode(defaults)) == defaults)
        let invalid = Data("""
            {"windowSeconds":20,"fps":100,"maxLongEdge":640,"jpegQuality":0.6,"maxBytes":1048576}
            """.utf8)
        #expect(throws: RollingBufferError.self) { try JSONDecoder().decode(RollingBufferOptions.self, from: invalid) }
    }

    @Test("surface seeds gate JPEG encoding and a repeat can outlive the original sample")
    func repeatAndWindowEviction() throws {
        let display = ScriptedDisplay(width: 128, height: 192)
        let surface = try #require(display.latestFrame?.surface)
        var history = RollingBufferHistory(options: try RollingBufferOptions(windowSeconds: 1, maxLongEdge: 64), uptime: 100)
        history.sample(surface, colorSpace: nil, at: 100)
        let first = try #require(history.frames.first)
        #expect(first.info.width == 43 && first.info.height == 64)
        #expect(history.bytes == first.jpeg.count)
        let pixel = try decodeTestImage(first.jpeg).pixel(x: 20, y: 25)
        #expect(pixel.isClose(to: Pixel(red: 0x20, green: 0x40, blue: 0x80), tolerance: 10))

        history.sample(surface, colorSpace: nil, at: 100.5)
        history.sample(surface, colorSpace: nil, at: 101.25)
        #expect(history.samples.map(\.changed) == [false, false])
        #expect(history.samples.map(\.frame) == [first.info.id, first.info.id])
        #expect(history.frames == [first] && history.bytes == first.jpeg.count)
        #expect(history.frame(secondsAgo: 0.25) == first)
        #expect(history.frame(secondsAgo: 1) == nil)

        display.show(blue: 0xDE, green: 0xBE, red: 0x22)
        history.sample(surface, colorSpace: nil, at: 101.5)
        let newest = try #require(history.frame(secondsAgo: 0))
        #expect(newest.info.id != first.info.id)
        #expect(history.frame(secondsAgo: 0.25) == first)
        history.advance(to: 102.375)
        #expect(history.frames == [newest] && history.bytes == newest.jpeg.count)
        #expect(history.frame(id: first.info.id) == nil)
        history.advance(to: 103)
        #expect(history.samples.isEmpty && history.frames.isEmpty && history.bytes == 0)
    }

    @Test("the byte budget evicts older JPEGs and their repeat samples first")
    func byteEviction() throws {
        let display = ScriptedDisplay(width: 768, height: 768)
        let surface = try #require(display.latestFrame?.surface)
        let options = try RollingBufferOptions(maxLongEdge: 768, jpegQuality: 0.95, maxBytes: 1_048_576)
        var history = RollingBufferHistory(options: options, uptime: 0)
        paintNoise(surface, seed: 1)
        history.sample(surface, colorSpace: nil, at: 0)
        let first = try #require(history.frames.first)
        history.sample(surface, colorSpace: nil, at: 0.25)
        paintNoise(surface, seed: 2)
        history.sample(surface, colorSpace: nil, at: 0.5)
        let second = try #require(history.frames.last)
        #expect(second.info.id == 1)
        #expect(first.jpeg.count + second.jpeg.count > options.maxBytes)
        #expect(history.frames == [second] && history.bytes == second.jpeg.count)
        #expect(history.samples.map(\.frame) == [second.info.id])
        #expect(history.frame(secondsAgo: 0.25) == nil)
    }

    @Test("events remember the visible frame and the first change after a tap or drag end")
    func eventCorrelation() throws {
        let display = ScriptedDisplay(width: 64, height: 64)
        let surface = try #require(display.latestFrame?.surface)
        var history = RollingBufferHistory(options: try RollingBufferOptions(windowSeconds: 2), uptime: 0)
        history.sample(surface, colorSpace: nil, at: 0)
        history.record(.init(kind: .tap, action: "tap", summary: "Tap"), from: 0.25, to: 0.25)
        history.record(.init(kind: .drag, action: "drag", summary: "Drag"), from: 0.25, to: 0.75)
        history.sample(surface, colorSpace: nil, at: 0.3)
        #expect(history.events(since: 0).allSatisfy { $0.frame == 0 && $0.nextChange == nil })
        display.show(blue: 70)
        history.sample(surface, colorSpace: nil, at: 0.5)
        #expect(history.events(since: 0).map(\.nextChange) == [1, nil])
        display.show(blue: 80)
        history.sample(surface, colorSpace: nil, at: 1)
        history.record(.init(kind: .tap, action: "late", summary: "Delivered after the change"), from: 0.625, to: 0.625)
        #expect(history.events(since: 0).map(\.frame) == [0, 0, 1])
        #expect(history.events(since: 0).map(\.nextChange) == [1, 2, 2])
        history.advance(to: 2.6)
        #expect(history.events(since: 0).map(\.frame) == [nil, nil])
        #expect(history.events(since: 0).map(\.nextChange) == [2, 2])
        history.advance(to: 3)
        #expect(history.events(since: 0).isEmpty)
    }

    @Test("sample and event histories stay bounded")
    func countCaps() throws {
        let surface = try #require(ScriptedDisplay(width: 64, height: 64).latestFrame?.surface)
        var history = RollingBufferHistory(options: .defaults, uptime: 0)
        for i in 0..<620 { history.sample(surface, colorSpace: nil, at: Double(i) / 100) }
        #expect(history.samples.count == 601 && history.frames.count == 1)
        for i in 0..<2_005 {
            history.record(.init(kind: .other, action: "input", summary: String(i)), from: 6.2, to: 6.2)
        }
        #expect(history.eventCount == 2_000)
        #expect(history.events(since: 0).first?.input.summary == "5")
    }

    @Test("started capture tracks inputs, exports JPEGs, and releases its display on stop")
    func lifecycleAndDump() async throws {
        try await withTemporaryDirectory { folder in
            let display = ObservedDisplay()
            let buffer = RollingFrameBuffer()
            #expect(display.subscriptions == 0)
            #expect(await buffer.status().isRunning == false)
            #expect(await buffer.frame(id: 0) == nil)

            try await buffer.start(display: display, options: try RollingBufferOptions(fps: 10, maxLongEdge: 64))
            #expect(display.subscriptions == 1)
            await #expect(throws: RollingBufferError.self) { try await buffer.start(display: display) }
            let first = try #require(await buffer.frame(secondsAgo: 0))
            await buffer.recordEvent(.init(kind: .tap, action: "tap", summary: "Open"))
            try await waitForSample { await buffer.status().samples >= 2 }
            let still = try await buffer.list()
            #expect(still.frames.count == 1 && still.samples.last?.changed == false)
            #expect(still.events.first?.frame == first.info.id)

            display.source.show(blue: 0xDD)
            try await waitForSample { await buffer.status().frames == 2 }
            await buffer.stop()
            #expect(display.subscriptions == 0)
            let snapshot = try await buffer.list()
            #expect(!snapshot.status.isRunning)
            let last = try #require(snapshot.frames.last)
            #expect(snapshot.events.first?.nextChange == last.id)
            #expect(try await buffer.frame(secondsAgo: 0)?.info == last)
            #expect(await buffer.frame(id: first.info.id) == first)
            #expect(try await buffer.list(sinceSeconds: 2, includeEvents: false).events.isEmpty)
            await #expect(throws: RollingBufferError.self) { try await buffer.list(sinceSeconds: -1) }
            await #expect(throws: RollingBufferError.self) { try await buffer.frame(secondsAgo: .infinity) }

            let exported = try await buffer.dump(to: folder)
            #expect(exported == snapshot)
            let manifest = try Data(contentsOf: folder.appending(path: "buffer.json"))
            #expect(try JSONDecoder().decode(RollingBufferSnapshot.self, from: manifest) == snapshot)
            let jpeg = try Data(contentsOf: folder.appending(path: last.file))
            #expect(jpeg.count == last.bytes)
            #expect(try decodeTestImage(jpeg).height == 64)
            await #expect(throws: (any Error).self) { try await buffer.dump(to: folder) }
            #expect(try Data(contentsOf: folder.appending(path: "buffer.json")) == manifest)

            try await buffer.start(display: display)
            #expect(await buffer.status().events == 0)
            display.source.endStream()
            try await waitForSample { await !buffer.status().isRunning }
            #expect(display.subscriptions == 0)
        }
    }

    @Test("goes on with the display a real device shows now, and with the old one while the size differs")
    func displayChanges() async throws {
        let (cable, folded, air) = (
            ScriptedDisplay(width: 80, height: 120), ScriptedDisplay(width: 120, height: 120),
            ScriptedDisplay(width: 80, height: 120, showsPictureAtStart: false)
        )
        let session = SwitchingSession(display: cable)
        let buffer = RollingFrameBuffer()
        try await buffer.start(display: cable, options: try RollingBufferOptions(fps: 10), following: session)
        session.show(folded)
        cable.show(blue: 0xDD)
        #expect(await waitUntil(timeout: .seconds(60)) { await buffer.status().frames == 2 })
        #expect(folded.subscribedAt == nil && cable.subscribers == 1)

        session.show(air)
        #expect(await waitUntil(timeout: .seconds(60)) { air.subscribers == 1 && cable.subscribers == 0 })
        air.show(blue: 0x10)
        #expect(await waitUntil(timeout: .seconds(60)) { await buffer.status().frames == 3 })
        // The display that was left may end without a consequence, the one that is sampled may not.
        cable.endStream()
        air.show(blue: 0xF0)
        #expect(await waitUntil(timeout: .seconds(60)) { await buffer.status().frames == 4 })
        air.endStream()
        #expect(await waitUntil(timeout: .seconds(60)) { await !buffer.status().isRunning })
        #expect(await waitUntil(timeout: .seconds(60)) { session.listeners == 0 && air.subscribers == 0 })
    }

    @Test("lets go of the session and its displays when it is stopped")
    func stopsFollowing() async throws {
        let (cable, air) = (ScriptedDisplay(width: 80, height: 120), ScriptedDisplay(width: 80, height: 120))
        let session = SwitchingSession(display: cable)
        let buffer = RollingFrameBuffer()
        try await buffer.start(display: cable, following: session)
        session.show(air)
        #expect(await waitUntil(timeout: .seconds(60)) { air.subscribers == 1 })
        await buffer.stop()
        #expect(await waitUntil(timeout: .seconds(60)) {
            session.listeners == 0 && cable.subscribers == 0 && air.subscribers == 0
        })
    }
}

private final class ObservedDisplay: DeviceDisplay {
    let source = ScriptedDisplay(width: 80, height: 120)
    private let subscriptionCount = Mutex(0)
    var subscriptions: Int { subscriptionCount.withLock { $0 } }
    var info: DisplayInfo { source.info }
    var latestFrame: DisplayFrame? { source.latestFrame }

    func frames() -> AsyncStream<DisplayFrame> {
        let upstream = source.frames()
        subscriptionCount.withLock { $0 += 1 }
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                for await frame in upstream { continuation.yield(frame) }
                continuation.finish()
            }
            continuation.onTermination = { [self] _ in
                task.cancel()
                subscriptionCount.withLock { $0 -= 1 }
            }
        }
    }
}

private func waitForSample(_ ready: () async -> Bool) async throws {
    for _ in 0..<100 {
        if await ready() { return }
        try await Task.sleep(for: .milliseconds(20))
    }
    try #require(await ready(), "The buffer did not reach the expected state")
}

private func paintNoise(_ surface: IOSurface, seed: UInt32) {
    surface.lock(options: [], seed: nil)
    defer { surface.unlock(options: [], seed: nil) }
    var random = seed
    for y in 0..<surface.height {
        let row = (surface.baseAddress + y * surface.bytesPerRow).assumingMemoryBound(to: UInt32.self)
        for x in 0..<surface.width {
            random ^= random << 13
            random ^= random >> 17
            random ^= random << 5
            row[x] = random | 0xFF00_0000
        }
    }
}
