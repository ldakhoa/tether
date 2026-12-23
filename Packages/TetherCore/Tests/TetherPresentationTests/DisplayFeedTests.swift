import CoreGraphics
import IOSurface
import Synchronization
import Testing
import TetherCore
@testable import TetherPresentation

@Suite("Display feed")
@MainActor
struct DisplayFeedTests {
    /// A display that sends what it is told to, and can change its size.
    private final class TestDisplay: DeviceDisplay {
        private let state = Mutex(DisplayInfo(pixelSize: CGSize(width: 16, height: 16), scale: 1))
        private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

        var info: DisplayInfo {
            get { state.withLock { $0 } }
            set { state.withLock { $0 = newValue } }
        }
        var latestFrame: DisplayFrame? { broadcaster.latest }
        func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }
        func frames(keeping count: Int) -> AsyncStream<DisplayFrame> { broadcaster.stream(keeping: count) }

        func send(_ sequence: UInt64) throws {
            let surface = try #require(IOSurface(properties: [
                .width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32,
            ]))
            broadcaster.send(DisplayFrame(surface: surface, sequence: sequence, info: info))
        }
    }

    /// The frames a presenter was given and put on screen, in order.
    private final class Shown: Sendable {
        let presenter = FramePresenter(pacing: .none)
        private let sequences: Mutex<[UInt64]>

        init() {
            sequences = Mutex([])
            presenter.onHandOver { [weak self] handOver in self?.sequences.withLock { $0.append(handOver.sequence) } }
        }

        func contains(_ sequence: UInt64) async throws -> Bool {
            for _ in 0..<200 {
                if sequences.withLock({ $0.contains(sequence) }) { return true }
                try await Task.sleep(for: .milliseconds(5))
            }
            return false
        }

        var all: [UInt64] { sequences.withLock { $0 } }
    }

    @Test("Frames reach the presenter while the main thread is busy")
    func offTheMainThread() async throws {
        let display = TestDisplay()
        let shown = Shown()
        let feed = DisplayFeed(display) { _ in Issue.record("The display did not change") }
        feed.show(in: shown.presenter, after: nil)
        try display.send(1)
        #expect(try await shown.contains(1))
        try display.send(2)
        // Not a suspension: nothing else runs on the main thread meanwhile.
        for _ in 0..<200 where !shown.all.contains(2) { usleep(5000) }
        #expect(shown.all == [1, 2])
        withExtendedLifetime(feed) {}
    }

    @Test("Only the frames after the given one are shown, and none while there is no presenter")
    func after() async throws {
        let display = TestDisplay()
        let hidden = Shown()
        let shown = Shown()
        let feed = DisplayFeed(display) { _ in }
        feed.show(in: hidden.presenter, after: 1)
        // The newest frame there is comes first in every stream: it is not to be seen again.
        try display.send(1)
        feed.show(in: nil, after: nil)
        try display.send(2)
        try await Task.sleep(for: .milliseconds(30))
        feed.show(in: shown.presenter, after: display.latestFrame?.sequence)
        try display.send(3)
        #expect(try await shown.contains(3))
        #expect(hidden.all.isEmpty)
        #expect(shown.all == [3])
        withExtendedLifetime(feed) {}
    }

    @Test("When the display changes, its next frame waits for the main thread, and so do those after it")
    func changes() async throws {
        let display = TestDisplay()
        let before = Shown()
        let after = Shown()
        var changed: [UInt64] = []
        weak var feed: DisplayFeed?
        let made = DisplayFeed(display) { frame in
            changed.append(frame.sequence)
            #expect(display.info.scale == 2)
            #expect(!before.all.contains(frame.sequence))
            // It is in the new presenter from the start.
            feed?.show(in: after.presenter, after: frame.sequence)
        }
        feed = made
        made.show(in: before.presenter, after: nil)
        try display.send(1)
        #expect(try await before.contains(1))
        display.info.scale = 2
        try display.send(2)
        try display.send(3)
        #expect(try await after.contains(3))
        try display.send(4)
        #expect(try await after.contains(4))
        #expect(changed == [2])
        #expect(before.all == [1])
        withExtendedLifetime(made) {}
    }

    @Test("A frame that waited while the display changed again is still of the display as it was")
    func changesTwice() async throws {
        let display = TestDisplay()
        var changed: [UInt64] = []
        let feed = DisplayFeed(display) { changed.append($0.sequence) }
        display.info.scale = 2
        // Nothing here gives the main thread away, so the first of these waits for it and the others for that.
        try display.send(1)
        try display.send(2)
        display.info.colorSpaceName = CGColorSpace.displayP3 as String
        try display.send(3)
        let shown = Shown()
        feed.show(in: shown.presenter, after: nil)
        #expect(try await shown.contains(3))
        #expect(changed == [1, 3])
        withExtendedLifetime(feed) {}
    }

    @Test("A frame that came before there was a presenter is shown in it, unless it is past")
    func beforeThePresenter() async throws {
        let display = TestDisplay()
        let (shown, late) = (Shown(), Shown())
        let feed = DisplayFeed(display) { _ in }
        try display.send(1)
        // Long enough for the feed to have taken it.
        try await Task.sleep(for: .milliseconds(50))
        feed.show(in: shown.presenter, after: nil)
        #expect(try await shown.contains(1))
        feed.show(in: late.presenter, after: 1)
        try await Task.sleep(for: .milliseconds(50))
        #expect(late.all.isEmpty)
        try display.send(2)
        #expect(try await late.contains(2))
        #expect(shown.all == [1])
        #expect(late.all == [2])
        withExtendedLifetime(feed) {}
    }

    @Test("A feed that is given up while a change waits for the main thread says nothing more")
    func givenUpDuringAChange() async throws {
        let display = TestDisplay()
        var changed: [UInt64] = []
        var feed: DisplayFeed? = DisplayFeed(display) { changed.append($0.sequence) }
        withExtendedLifetime(feed) {}
        display.info.scale = 2
        try display.send(1)
        // Not a suspension: the change waits for this.
        usleep(50_000)
        #expect(changed.isEmpty)
        feed = nil
        try await Task.sleep(for: .milliseconds(50))
        #expect(changed.isEmpty)
    }

    @Test("Frames that come together are all handed on")
    func together() async throws {
        let display = TestDisplay()
        let received = Mutex<[UInt64]>([])
        let frames = display.frames(keeping: 4)
        for sequence in 1...6 { try display.send(UInt64(sequence)) }
        let reader = Task { for await frame in frames { received.withLock { $0.append(frame.sequence) } } }
        for _ in 0..<200 where received.withLock({ $0.last }) != 6 { try await Task.sleep(for: .milliseconds(5)) }
        reader.cancel()
        // The newest four of them: a reader that is stuck does not get everything it missed.
        #expect(received.withLock { $0 } == [3, 4, 5, 6])
    }

    @Test("A feed nobody keeps stops")
    func ends() async throws {
        let display = TestDisplay()
        let shown = Shown()
        var feed: DisplayFeed? = DisplayFeed(display) { _ in }
        feed?.show(in: shown.presenter, after: nil)
        try display.send(1)
        #expect(try await shown.contains(1))
        feed = nil
        try await Task.sleep(for: .milliseconds(20))
        try display.send(2)
        try await Task.sleep(for: .milliseconds(30))
        #expect(shown.all == [1])
    }
}
