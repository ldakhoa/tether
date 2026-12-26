#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import TetherRemoteKit
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A browser page that watches a fake iPhone Duo, keeping what the host says of its 3D model.
private final class DuoPage: Sendable {
    static let device = FakeBackend.sampleFoldable()

    let loop: BrowserLoopback
    private let link: ClientLink
    private let messages = Mutex<[HostMessage]>([])
    private let established = Mutex(false)
    private let reader = Mutex<Task<Void, Never>?>(nil)
    private let requests = Mutex<UInt32>(0)

    init() async throws {
        loop = try await BrowserLoopback(devices: [Self.device])
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("pairing did not open") }
        link = ClientLink(channel: channel, connection: try RemoteClientConnection.pair(config: loop.credentials.config, code: code))
        let task = Task { [weak self] in
            do {
                for try await data in channel.incoming() {
                    guard let self else { return }
                    for event in try self.link.receive(data) {
                        switch event {
                        case .established: self.established.withLock { $0 = true }
                        case .message(let message): self.messages.withLock { $0.append(message) }
                        default: break
                        }
                    }
                }
            } catch {}
        }
        reader.withLock { $0 = task }
        link.flush()
        try await eventually("the page to be connected") { established.withLock { $0 } }
    }

    func close() {
        reader.withLock { $0?.cancel() }
        link.channel.close()
        loop.cleanUp()
    }

    /// Starts another stream of the device and returns its number.
    func start() async throws -> UInt32 {
        let id = requests.withLock { value -> UInt32 in
            value += 1
            return value
        }
        link.send(.startStream(requestId: id, request: StreamRequest(
            deviceId: Self.device.id.rawValue, maxFps: 30, maxLongSide: 320, codecs: [.h264]
        )))
        let answer = { [self] in
            messages.withLock { messages in
                messages.lazy.compactMap { if case .reply(id, let result) = $0 { result } else { nil } }.first
            }
        }
        try await eventually("an answer to request \(id)") { answer() != nil }
        guard case .streamStarted(let info) = answer() else { throw TestFailure("no stream: \(String(describing: answer()))") }
        return info.streamId
    }

    func stop(_ stream: UInt32) { link.send(.stopStream(streamId: stream)) }

    func fold(_ target: RemoteFoldTarget) {
        link.send(.setPosture(requestId: 1000, deviceId: Self.device.id.rawValue, target: target))
    }

    func show(_ stream: UInt32, width: Float, enabled: Bool = true) {
        link.send(.configureFoldableModel(
            streamId: stream, enabled: enabled, viewWidth: width, viewHeight: 600, pixelsPerPoint: 1, appearance: .dark
        ))
    }

    /// The model's frames of `stream` so far.
    func frames(_ stream: UInt32) -> [RemoteFoldableModelFrame] {
        messages.withLock { messages in
            messages.compactMap { if case .foldableModelFrame(let frame) = $0, frame.streamId == stream { frame } else { nil } }
        }
    }

    /// Whether the host said that there is no model for `stream`.
    func isUnavailable(_ stream: UInt32) -> Bool {
        messages.withLock { $0.contains { if case .foldableModelUnavailable(stream) = $0 { true } else { false } } }
    }

    /// Waits for a settled frame of the model `width` wide after the first `count`, acknowledging all.
    func settled(_ stream: UInt32, width: Float, after count: Int = 0) async throws -> RemoteFoldableModelFrame {
        var found: RemoteFoldableModelFrame?
        do {
            try await eventually("a frame of stream \(stream)'s model \(width) wide", timeout: .seconds(20)) {
                let frames = frames(stream)
                if let last = frames.last { link.send(.foldableModelAck(streamId: stream, sequence: last.sequence)) }
                found = frames.dropFirst(count).last { $0.settled && $0.viewWidth == width }
                return found != nil
            }
        } catch {
            let last = frames(stream).last.map { "the last \($0.viewWidth) wide, \($0.settled ? "settled" : "moving")" } ?? "none"
            throw TestFailure("\(error); \(frames(stream).count - count) frames came, \(last)\(isUnavailable(stream) ? ", no model" : "")")
        }
        return found!
    }

    /// Long enough for a model that is drawn to have sent something.
    func pause() async throws { try await Task.sleep(for: .milliseconds(400)) }
}

extension Foldable3DTests {
    /// Whether this Mac has Xcode's model; without it these tests have nothing to look at. Loads it, so
    /// that the time a busy Mac takes for that does not count as time without a frame.
    private static func hasModel() async -> Bool { await Foldable3DStore.shared.model() != nil }

    @Test func theModelOfAStreamGoesOnWhenItsReplacementEnds() async throws {
        guard await Self.hasModel() else { return }
        let page = try await DuoPage()
        defer { page.close() }
        let old = try await page.start()
        page.show(old, width: 500)
        _ = try await page.settled(old, width: 500)

        let refused = try await page.start()
        let before = page.frames(old)
        // The page is laid out anew and the device opened while the page has not decided yet.
        page.show(old, width: 640)
        page.fold(.posture(.open))
        try await page.pause()
        #expect(page.frames(old).count == before.count, "the old model went on although another stream replaces it")

        page.stop(refused)
        let last = try #require(before.last)
        let frame = try await page.settled(old, width: 640, after: before.count)
        #expect(frame.activeDisplay == .inner && frame.hingeAngle > 170)
        let sequences = page.frames(old).map(\.sequence)
        #expect(zip(sequences, sequences.dropFirst()).allSatisfy(<), "a page passes over a frame that is not newer")
        #expect(frame.sequence > last.sequence)

        // Nothing changed this time, but the page may have missed a frame.
        let count = page.frames(old).count
        page.stop(try await page.start())
        _ = try await page.settled(old, width: 640, after: count)

        // A model given up in between stays away.
        let third = try await page.start()
        page.show(old, width: 640, enabled: false)
        let given = page.frames(old).count
        page.stop(third)
        try await page.pause()
        #expect(page.frames(old).count == given)
    }

    @Test func onlyTheModelOfTheNewestStreamThatRunsIsDrawn() async throws {
        guard await Self.hasModel() else { return }
        let page = try await DuoPage()
        defer { page.close() }
        let first = try await page.start()
        page.show(first, width: 500)
        _ = try await page.settled(first, width: 500)
        let second = try await page.start()
        page.show(second, width: 520)
        _ = try await page.settled(second, width: 520)
        let third = try await page.start()
        let drawn = (page.frames(first).count, page.frames(second).count)

        page.stop(third)
        _ = try await page.settled(second, width: 520, after: drawn.1)
        #expect(page.frames(first).count == drawn.0, "two models were drawn at once")

        // The one in the middle ends while another replaces both.
        let fourth = try await page.start()
        page.stop(second)
        try await page.pause()
        #expect(page.frames(first).count == drawn.0)
        page.stop(fourth)
        _ = try await page.settled(first, width: 500, after: drawn.0)

        // An old stream the page did stop has nothing to go on with.
        let last = try await page.start()
        page.stop(first)
        let count = page.frames(first).count
        page.stop(last)
        try await page.pause()
        #expect(page.frames(first).count == count)
    }

    @Test func aModelAskedForWhileAStreamIsBeingReplacedIsAnsweredWhenTheReplacementEnds() async throws {
        let previous = Foldable3DLocator.overrideModelURL
        Foldable3DLocator.overrideModelURL = URL(filePath: "/nonexistent/V68.usdz")
        await Foldable3DStore.shared.reset()
        defer { Foldable3DLocator.overrideModelURL = previous }
        do {
            let page = try await DuoPage()
            defer { page.close() }
            let old = try await page.start()
            let refused = try await page.start()
            page.show(old, width: 500)
            try await page.pause()
            #expect(!page.isUnavailable(old))
            page.stop(refused)
            try await eventually("the answer about the model", timeout: .seconds(20)) { page.isUnavailable(old) }
        }
        await Foldable3DStore.shared.reset()
    }
}
#endif
