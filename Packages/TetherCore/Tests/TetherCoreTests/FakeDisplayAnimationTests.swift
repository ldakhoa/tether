import CoreGraphics
import Dispatch
import Foundation
import IOSurface
import Synchronization
import Testing
import TetherCore
@testable import TetherCoreTesting

/// Pixels of a frame, read back from its surface.
private func barPosition(in surface: IOSurface, row: Int) -> Int? {
    surface.lock(options: .readOnly, seed: nil)
    defer { surface.unlock(options: .readOnly, seed: nil) }
    let line = surface.baseAddress + row * surface.bytesPerRow
    let isBar = { (x: Int) -> Bool in line.load(fromByteOffset: x * 4, as: UInt32.self) == FakeDisplay.animationBarPixel }
    let width = surface.width
    // The bar's start: a bar pixel whose left neighbour (wrapping) is not one.
    return (0..<width).first { isBar($0) && !isBar(($0 + width - 1) % width) }
}

private func pixel(_ x: Int, _ y: Int, in frame: DisplayFrame) -> UInt32 {
    let surface = frame.surface
    surface.lock(options: .readOnly, seed: nil)
    defer { surface.unlock(options: .readOnly, seed: nil) }
    return (surface.baseAddress + y * surface.bytesPerRow).load(fromByteOffset: x * 4, as: UInt32.self)
}

/// A frame as read the moment it arrived.
private struct Received {
    var frame: DisplayFrame
    var barLeft: Int?
}

/// Collects frames for `seconds`, optionally replacing time lost to coalesced timer ticks.
private func collect(from display: FakeDisplay, seconds: Double, replacingMissedTicksAt rate: Int? = nil) async -> [Received] {
    let deadline = ContinuousClock.now + .seconds(seconds)
    let task = Task { () -> [Received] in
        var received: [Received] = []
        for await frame in display.frames() {
            received.append(Received(frame: frame, barLeft: barPosition(in: frame.surface, row: 100)))
        }
        return received
    }
    try? await Task.sleep(until: deadline, clock: .continuous)
    // A late timer can deliver several ticks at once. Give it one extra interval per missed
    // tick, at most another sample, so that only actual frames count towards the minimum.
    if let rate, let missed = display.animationStatistics?.missedTicks, missed > 0 {
        let extra = min(seconds, Double(missed) / Double(rate))
        // real-time: The display uses a dispatch timer and the test measures its actual rate.
        try? await Task.sleep(until: deadline + .seconds(extra), clock: .continuous)
    }
    task.cancel()
    return await task.value
}

@Suite struct FakeDisplayAnimationTests {
    private func makeDisplay() -> FakeDisplay {
        FakeDisplay(pixelSize: CGSize(width: 240, height: 480), scale: 2)
    }

    @Test func aDisplayThatIsNotAnimatedPublishesOnlyItsFirstPicture() async {
        let display = makeDisplay()
        #expect(!display.isAnimating)
        #expect(display.animationStatistics == nil)
        let frames = await collect(from: display, seconds: 0.3)
        #expect(frames.count == 1)
        #expect(frames.first?.frame.sequence == 1)
    }

    @Test(arguments: [60, 120])
    func publishesFramesAtTheRateAndNumbersThemInOrder(rate: Int) async throws {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: Double(rate))
        let started = ContinuousClock.now
        let frames = await collect(from: display, seconds: 1, replacingMissedTicksAt: rate)
        let seconds = (ContinuousClock.now - started) / .seconds(1)
        let statistics = display.animationStatistics
        display.stopAnimating()
        let missed = Double(try #require(statistics).missedTicks)
        try #require(frames.count >= 50)
        #expect(!display.isAnimating)
        // The subscription replays the latest frame, then each new one. A consumer may skip a
        // frame under load, but never sees one twice or out of order.
        let sequences = frames.map(\.frame.sequence)
        #expect(sequences == sequences.sorted())
        #expect(Set(sequences).count == sequences.count)
        let span = Double(sequences.last! - sequences.first!)
        let scale = Double(rate) / 60
        #expect(span >= 50 * scale && span <= 65 * scale * seconds, "published \(span) frames in \(seconds) s at \(rate) a second")
        // Count timer ticks as well, so extra time cannot conceal a slow clock.
        let ticks = span + missed
        #expect(ticks >= 50 * scale * seconds && ticks <= 65 * scale * seconds, "\(ticks) ticks in \(seconds) s")
    }

    @Test func theBarAdvancesTheSameAmountEveryFrame() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 60)
        let frames = await collect(from: display, seconds: 0.5)
        display.stopAnimating()
        let surfaceWidth = frames[0].frame.surface.width
        var checked = 0
        for (earlier, later) in zip(frames, frames.dropFirst()) {
            // A consumer under load may skip frames: the bar moved by that many steps.
            let gap = Int(later.frame.sequence - earlier.frame.sequence)
            guard gap >= 1 else { continue }
            guard let from = earlier.barLeft, let to = later.barLeft else {
                Issue.record("no bar in a frame")
                continue
            }
            #expect((to - from + surfaceWidth) % surfaceWidth == gap * FakeDisplay.animationBarStep % surfaceWidth)
            checked += 1
        }
        #expect(checked > 8)
    }

    @Test func nothingIsDrawnOverAFrameThatSomebodyKeeps() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 120)
        // More than the animation has surfaces of its own.
        let frames = await collect(from: display, seconds: 0.3)
        display.stopAnimating()
        #expect(frames.count > 12)
        #expect(frames.map { barPosition(in: $0.frame.surface, row: 100) } == frames.map(\.barLeft))
        #expect(Set(frames.map { ObjectIdentifier($0.frame.surface) }).count == frames.count)
    }

    @Test func surfacesThatNobodyKeepsAreDrawnIntoAgain() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 120)
        var surfaces: Set<UInt32> = []
        var frames = 0
        for await frame in display.frames() {
            surfaces.insert(IOSurfaceGetID(frame.surface))
            frames += 1
            if frames == 30 { break }
        }
        display.stopAnimating()
        // The first is the display's picture before it moved.
        #expect(surfaces.count <= 7)
    }

    @Test func consecutiveFramesDifferInTheirRows() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 60)
        // Column 5 is clear of the bar for the first frames; the scrolling rows change it.
        var pixels: Set<UInt32> = []
        var frames = 0
        for await frame in display.frames() {
            pixels.insert(pixel(5, 200, in: frame))
            frames += 1
            if frames == 4 { break }
        }
        display.stopAnimating()
        #expect(pixels.count > 1)
    }

    @Test func aTouchShowsOnTheMovingPictureAndPublishesNothingOnItsOwn() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 30)
        let before = display.animationStatistics?.frames ?? 0
        display.render(touch: CGPoint(x: 60, y: 100))
        let after = display.animationStatistics?.frames ?? 0
        #expect(after - before <= 1)
        let frames = await collect(from: display, seconds: 0.3)
        display.stopAnimating()
        // The disc's centre, in pixels, is orange; the bar is elsewhere in a frame this early.
        let centre = pixel(120, 200, in: frames.last!.frame)
        #expect(centre == 0xFFFF_9E0A || centre == FakeDisplay.animationBarPixel)
    }

    @Test func theSourceHoldsItsRate() async throws {
        let display = FakeDisplay(pixelSize: CGSize(width: 1206, height: 2622), scale: 3)
        display.startAnimating(framesPerSecond: 120)
        let started = ContinuousClock.now
        try? await Task.sleep(for: .seconds(3))
        let elapsed = ContinuousClock.now - started
        let animator = display.animator.withLock { $0 }
        let accounting = try #require(animator?.timerAccounting)
        display.stopAnimating()
        let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
        // The source's clock keeps the rate. A Mac that is too busy to draw a tick's picture in time draws
        // one for several ticks, and the source has to say how many it left out.
        let rate = Double(accounting.ticks) / seconds
        #expect(abs(rate - 120) / 120 < 0.03, "\(rate) ticks a second, \(accounting)")
        #expect(accounting.statistics.frames == accounting.deliveries + 1)
        #expect(accounting.statistics.missedTicks == accounting.ticks - accounting.deliveries)
    }

    @Test func jitterDeliversFramesUnevenlyButKeepsTheRateAndTheSteps() async throws {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 60, jitterMilliseconds: 6)
        let started = ContinuousClock.now
        let frames = await collect(from: display, seconds: 1)
        let seconds = (ContinuousClock.now - started) / .seconds(1)
        let animator = display.animator.withLock { $0 }
        let accounting = try #require(animator?.timerAccounting)
        display.stopAnimating()
        let statistics = accounting.statistics
        let sequences = frames.map(\.frame.sequence)
        #expect(sequences == sequences.sorted())
        let span = Double(sequences.last! - sequences.first!)
        #expect(span >= 50 && span <= 65 * seconds, "published \(span) frames in \(seconds) s at 60 a second")
        // Some frame was held back by a good part of the 6 ms, none by more.
        let longest = statistics.longestDelayMicros
        #expect(longest > 3000 && longest <= 6000, "longest delay \(longest) µs")
        // There is one draw per timer delivery plus frame zero. Count merged ticks separately.
        #expect(statistics.frames + accounting.pendingFrames == accounting.deliveries + 1)
        #expect(statistics.missedTicks == accounting.ticks - accounting.deliveries)
        let surfaceWidth = frames[0].frame.surface.width
        for (earlier, later) in zip(frames, frames.dropFirst()) {
            let gap = Int(later.frame.sequence - earlier.frame.sequence)
            guard gap >= 1, let from = earlier.barLeft, let to = later.barLeft else { continue }
            #expect((to - from + surfaceWidth) % surfaceWidth == gap * FakeDisplay.animationBarStep % surfaceWidth)
        }
    }

    @Test(arguments: [false, true])
    func jitterPublishesEveryDeliveryInOrder(merged: Bool) throws {
        let width = 240
        var deliveries = Array(repeating: 1, count: 120)
        if merged { deliveries[60] = 3 }
        let ticks = deliveries
        let received = Mutex<[Int?]>([])
        let publishedLastFrame = DispatchSemaphore(value: 0)
        let animator = FakeDisplayAnimator(
            width: width, height: 120, scale: 1, framesPerSecond: 60, jitterMicroseconds: 6000
        ) { surface, _ in
            let count = received.withLock { bars in
                bars.append(barPosition(in: surface, row: 100))
                return bars.count
            }
            if count == ticks.count + 1 { publishedLastFrame.signal() }
        }

        // The next draw releases each pending frame. The last frame has to use its delayed callback.
        #expect(animator.start(tickCounts: ticks) == 120)
        try #require(publishedLastFrame.wait(timeout: .now() + .seconds(5)) == .success)
        let accounting = animator.timerAccounting
        let statistics = accounting.statistics
        #expect(accounting.deliveries == 120)
        #expect(accounting.ticks == (merged ? 122 : 120))
        let expected: [Int?] = (0...120).map { $0 * FakeDisplay.animationBarStep % width }
        #expect(received.withLock { $0 } == expected)
        #expect(statistics.frames == 121)
        #expect(statistics.missedTicks == (merged ? 2 : 0))
        #expect(statistics.longestDelayMicros > 3000 && statistics.longestDelayMicros <= 6000)
    }

    @Test func coalescedTicksAdvanceOneFrameAndCountEachMiss() {
        let received = Mutex<[Int?]>([])
        let drawn = Mutex<[Int]>([])
        let animator = FakeDisplayAnimator(width: 240, height: 120, scale: 1, framesPerSecond: 60) { surface, drawnAt in
            received.withLock { $0.append(barPosition(in: surface, row: 100)) }
            drawn.withLock { $0.append(Int((drawnAt * 60).rounded())) }
        }

        #expect(animator.start(tickCounts: [1, 4, 2, 1]) == 5)
        let statistics = animator.statistics
        let expected: [Int?] = (0...4).map { $0 * FakeDisplay.animationBarStep }
        #expect(received.withLock { $0 } == expected)
        // A frame's time counts the ticks that were merged away before it.
        #expect(drawn.withLock { $0 } == [0, 1, 5, 7, 8])
        #expect(statistics.frames == 5)
        #expect(statistics.missedTicks == 4)
        #expect(statistics.longestDelayMicros == 0)
    }

    @Test func withoutJitterNoFrameIsHeldBack() async {
        let display = makeDisplay()
        display.startAnimating(framesPerSecond: 60)
        try? await Task.sleep(for: .seconds(0.3))
        #expect(display.animationStatistics?.longestDelayMicros == 0)
        display.stopAnimating()
    }

    @Test func aSessionAnimatesItsDisplaysAndABackendAnimatesItsSessions() async throws {
        let backend = FakeBackend()
        backend.setAnimation(framesPerSecond: 60)
        let session = try await backend.openSession(for: "FAKE-IPHONE")
        let fake = try #require(session as? FakeSession)
        #expect(fake.fakeDisplay.isAnimating)
        fake.fakeDisplay.stopAnimating()

        let still = FakeBackend()
        let stillSession = try #require(try await still.openSession(for: "FAKE-IPHONE") as? FakeSession)
        #expect(!stillSession.fakeDisplay.isAnimating)
    }
}
