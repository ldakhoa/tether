import Foundation
import IOSurface
import Metal
import QuartzCore
import Testing
import TetherCore

@testable import TetherPresentation

/// A window server that, some time after each refresh, works on what the next one shows. It takes the
/// newest picture a moment after it starts, and when it is done it lets go of the surfaces that were
/// replaced before it started.
final class WindowServer {
    /// Seconds after a refresh at which it starts, takes the picture and is done.
    struct Work {
        var start: TimeInterval
        var latch: TimeInterval
        var end: TimeInterval
        /// How much each of them differs from one refresh to the next.
        var spread: TimeInterval

        static let light = Work(start: 0.001_9, latch: 0.002_8, end: 0.004_2, spread: 0.000_3)
        /// As with a large display that is being recorded.
        static let heavy = Work(start: 0.003_9, latch: 0.008_3, end: 0.010_0, spread: 0.000_5)
        /// More than it can do in a refresh.
        static let tooMuch = Work(start: 0.001_9, latch: 0.022, end: 0.024, spread: 0.002)
    }

    let display: DisplayTiming
    var work: Work
    /// The share of refreshes for which it is several milliseconds late.
    var hiccups = 0.0
    /// The share of refreshes from which on it takes several milliseconds longer for a few pictures in a
    /// row, as it does on a Mac that is busy.
    var slowSpells = 0.0
    /// Whether it draws the window at all: it does not when other windows cover it.
    var drawsWindow = true

    private var random: Random
    private var updates: [Work] = []
    private var slowFor = 0
    private let first: Double
    private var held: [(surface: IOSurface, until: TimeInterval)] = []

    init(display: DisplayTiming, work: Work, from time: TimeInterval, seed: UInt64) {
        self.display = display
        self.work = work
        random = Random(seed: seed &+ 1_000)
        first = ((time - display.refresh) / display.interval).rounded(.down) - 1
    }

    func refresh(_ number: Int) -> TimeInterval {
        display.refresh + (first + Double(number)) * display.interval
    }

    /// When it does its work after a refresh, given as times.
    func update(_ number: Int) -> Work {
        while updates.count <= number {
            let late = random.unit() < hiccups ? 0.004 + 0.02 * random.unit() : 0
            let start = refresh(updates.count) + work.start + work.spread * random.normal() + late
            if slowSpells > 0, slowFor == 0, random.unit() < slowSpells { slowFor = 3 + Int(4 * random.unit()) }
            let slow = slowFor > 0 ? 0.003 + 0.003 * random.unit() : 0
            slowFor = max(0, slowFor - 1)
            let latch = start + max(0.000_3, work.latch - work.start + work.spread * random.normal()) + slow
            let end = latch + max(0.000_3, work.end - work.latch + work.spread * random.normal())
            updates.append(Work(start: start, latch: latch, end: end, spread: 0))
        }
        return updates[number]
    }

    /// A surface came on a layer.
    func take(_ surface: IOSurface) { surface.incrementUseCount() }

    /// Another surface took its place at `time`.
    func replace(_ surface: IOSurface, at time: TimeInterval) {
        guard drawsWindow else { return held.append((surface, .infinity)) }
        var number = max(0, Int((time - refresh(0)) / display.interval) - 1)
        while update(number).start < time { number += 1 }
        held.append((surface, update(number).end))
    }

    /// Lets time pass.
    func advance(to time: TimeInterval) {
        for item in held where item.until <= time { item.surface.decrementUseCount() }
        held.removeAll { $0.until <= time }
    }
}

/// A presenter whose thread and window server are this test's, so that minutes pass in no time.
final class Mirror {
    let presenter = FramePresenter(pacing: .source, thread: nil)
    let server: WindowServer
    /// What is known about the window server's start, and what about its start for this display.
    var starts: [DisplayTiming.Mode: CompositeStart] = [:]
    var start: CompositeStart? { starts[server.display.mode] }
    private(set) var arrivals: [TimeInterval] = []
    /// The number of each frame handed over, and when.
    private(set) var handedOver: [(frame: Int, time: TimeInterval)] = []

    private let layer: PictureLayer
    private var marker: IOSurface?
    private let surfaces = (0..<16).map { _ in
        IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32])!
    }

    /// How much the window server has to do from the frame with this number on.
    var workFrom: [Int: WindowServer.Work] = [:]
    /// Someone touches the device just before this frame comes.
    var touchedBefore: Int?

    init(server: WindowServer, knowsDisplay: Bool) {
        self.server = server
        layer = presenter.makeLayer()
        if knowsDisplay { presenter.setDisplay(server.display) }
    }

    /// - Parameter saysWhenDrawn: Whether the frames come with the time the device drew them.
    func play(_ stream: Stream, saysWhenDrawn: Bool = true) {
        for frame in stream.frames {
            while let due = presenter.nextTime, due <= frame.arrival { handOver(at: due) }
            if let work = workFrom[arrivals.count] { server.work = work }
            if touchedBefore == arrivals.count { presenter.inputOccurred(at: frame.arrival) }
            let picture = DisplayFrame(
                surface: surfaces[arrivals.count % surfaces.count], sequence: UInt64(arrivals.count), sourceTime: saysWhenDrawn ? frame.source : nil
            )
            presenter.present(picture.hold, of: picture, arrival: frame.arrival)
            arrivals.append(frame.arrival)
        }
        while let due = presenter.nextTime { handOver(at: due) }
    }

    private func handOver(at time: TimeInterval) {
        server.advance(to: time)
        guard let picture = presenter.takeDueFrame(at: time, starts: &starts) else { return }
        presenter.show(picture, at: time)
        #expect(layer.picture.contents as? IOSurface === picture.hold.surface)
        if let new = layer.marker.contents as? IOSurface, new !== marker {
            server.take(new)
            if let marker { server.replace(marker, at: time) }
            marker = new
        }
        handedOver.append((Int(picture.sequence), time))
    }

    /// What became of some of the frames.
    struct Shown {
        /// Frames that were never on the display, and refreshes that showed the frame before once more.
        var dropped = 0
        var repeated = 0
        /// How many refreshes each frame was on the display for, but for the last one, which stays.
        var refreshes: [Int] = []
        /// How long it took from the arrival of a frame until it was on the display, on average.
        var delay = 0.0
    }

    /// What the display showed of the frames from `first` on.
    func shown(from first: Int = 0, to last: Int = .max) -> Shown {
        var result = Shown()
        var next = 0
        var newest = -1
        var refresh = 0
        while next < handedOver.count {
            let latch = server.update(refresh).latch
            let before = newest
            while next < handedOver.count, handedOver[next].time <= latch { newest = handedOver[next].frame; next += 1 }
            refresh += 1
            guard newest >= first, newest <= last else { continue }
            if newest == before {
                result.repeated += 1
                result.refreshes[result.refreshes.count - 1] += 1
            } else {
                result.dropped += newest - max(before, first - 1) - 1
                result.refreshes.append(1)
                result.delay += server.refresh(refresh) - arrivals[newest]
            }
        }
        result.refreshes = result.refreshes.dropLast()
        result.delay /= Double(max(result.refreshes.count, 1))
        return result
    }
}

@Suite("Frame presenter")
struct FramePresenterTests {
    /// Frames before this one are the time it takes to know the source and the window server.
    private static let settled = 180

    private static func display(phase: Double = 0, rate: Double = 59.992) -> DisplayTiming {
        DisplayTiming(id: 7, refresh: 100 + phase / rate, interval: 1 / rate)
    }

    private static func mirror(
        phase: Double = 0, rate: Double = 59.992, work: WindowServer.Work = .light, seed: UInt64 = 1, knowsDisplay: Bool = true
    ) -> Mirror {
        let server = WindowServer(display: display(phase: phase, rate: rate), work: work, from: 100, seed: seed)
        return Mirror(server: server, knowsDisplay: knowsDisplay)
    }

    // MARK: The window server

    @Test("At most 2 of 1,200 frames share a refresh, wherever in the refresh they come",
          arguments: [WindowServer.Work.light, .heavy], [59.992, 60.008])
    func keepsClear(_ work: WindowServer.Work, _ rate: Double) {
        let phases = 64
        var without = 0.0
        var with = 0.0
        for phase in 0..<phases {
            let stream = Stream.uneven(seconds: 23, seed: UInt64(phase + 1))
            func missed(knowsDisplay: Bool) -> Double {
                let mirror = Self.mirror(
                    phase: Double(phase) / Double(phases), rate: rate, work: work, seed: UInt64(phase), knowsDisplay: knowsDisplay
                )
                mirror.play(stream)
                let shown = mirror.shown(from: Self.settled)
                return Double(max(shown.dropped, shown.repeated)) * 1_200 / Double(stream.frames.count - Self.settled)
            }
            without += missed(knowsDisplay: false) / Double(phases)
            let missed = missed(knowsDisplay: true)
            with += missed / Double(phases)
            #expect(missed <= 2)
        }
        #expect(without > 10)
        #expect(with < 0.5)
    }

    @Test("Frames of a source that does not say when it drew them keep clear of the window server too",
          arguments: [0.000_1, 0.000_6], [WindowServer.Work.light, .heavy])
    func keepsClearWithoutSourceTimes(_ unevenness: Double, _ work: WindowServer.Work) {
        let (without, with) = Self.missedOnArrival(unevenness: unevenness, work: work)
        #expect(Self.mean(without) > 10)
        #expect(Self.mean(with) < 0.5)
        #expect(with.allSatisfy { $0 <= 3 })
    }

    @Test("Frames that come very unevenly keep clear of the window server once its time is known",
          arguments: [WindowServer.Work.light, .heavy])
    func keepsVeryUnevenFramesClear(_ work: WindowServer.Work) {
        var starts: [DisplayTiming.Mode: CompositeStart] = [:]
        for phase in 0..<8 {
            let mirror = Self.mirror(phase: Double(phase) / 8, work: work)
            mirror.starts = starts
            mirror.play(.uneven(seconds: 10, seed: UInt64(phase + 1)))
            starts = mirror.starts
        }
        let (without, with) = Self.missedOnArrival(unevenness: 0.001, work: work, starts: starts)
        #expect(Self.mean(without) > 40)
        #expect(Self.mean(with) < 1)
        #expect(with.allSatisfy { $0 <= 6 })
    }

    /// How many of 1,200 frames that say nothing about when they were drawn were lost, or were shown
    /// twice, for different times of the refresh: without and with a display to keep clear of.
    private static func missedOnArrival(
        unevenness: Double, work: WindowServer.Work, starts: [DisplayTiming.Mode: CompositeStart] = [:]
    ) -> (without: [Double], with: [Double]) {
        var result: (without: [Double], with: [Double]) = ([], [])
        for phase in 0..<32 {
            let stream = Stream(seconds: 23, seed: UInt64(phase + 1)) { max(-0.004, unevenness * $0.normal()) }
            func missed(knowsDisplay: Bool) -> Double {
                let mirror = mirror(phase: Double(phase) / 32, rate: phase.isMultiple(of: 2) ? 59.992 : 60.008, work: work,
                                    seed: UInt64(phase), knowsDisplay: knowsDisplay)
                mirror.starts = starts
                mirror.play(stream, saysWhenDrawn: false)
                let shown = mirror.shown(from: settled)
                return Double(max(shown.dropped, shown.repeated)) * 1_200 / Double(stream.frames.count - settled)
            }
            result.without.append(missed(knowsDisplay: false))
            result.with.append(missed(knowsDisplay: true))
        }
        return result
    }

    private static func mean(_ values: [Double]) -> Double { values.reduce(0, +) / Double(values.count) }

    @Test("Frames that come more rarely than the display refreshes are on it equally long",
          arguments: [(30, 59.992), (30, 119.98), (60, 119.98)])
    func slowerThanDisplay(_ framesPerSecond: Double, _ rate: Double) {
        let usual = Int((rate / framesPerSecond).rounded())
        var without = 0.0
        var with = 0.0
        for phase in 0..<32 {
            let stream = Stream(seconds: 43, framesPerSecond: framesPerSecond, seed: UInt64(phase + 1)) { max(-0.004, 0.000_59 * $0.normal()) }
            func uneven(knowsDisplay: Bool) -> Double {
                let mirror = Self.mirror(phase: Double(phase) / 32, rate: rate, seed: UInt64(phase), knowsDisplay: knowsDisplay)
                mirror.play(stream)
                let refreshes = mirror.shown(from: Self.settled).refreshes
                return Double(refreshes.count { $0 != usual }) * 1_200 / Double(refreshes.count)
            }
            without += uneven(knowsDisplay: false) / 32
            with += uneven(knowsDisplay: true) / 32
        }
        // The two rates are not quite multiples of each other, and one refresh has to go now and then.
        let slips = abs(rate - framesPerSecond * Double(usual)) / framesPerSecond * 1_200
        #expect(without > 20)
        #expect(with < slips + 1.5)
    }

    @Test("A device and a display with slightly different rates slip once each time they pass each other",
          arguments: [59.85, 59.95, 60.05, 60.15], [true, false])
    func slips(_ rate: Double, _ saysWhenDrawn: Bool) {
        let mirror = Self.mirror(phase: 0.3, rate: rate)
        mirror.play(.uneven(seconds: 200, seed: 8), saysWhenDrawn: saysWhenDrawn)
        let shown = mirror.shown(from: Self.settled)
        // 0.05 Hz apart: ten refreshes too few or too many in 200 seconds.
        let passes = abs(rate - 60) * 200
        let (slips, others) = rate < 60 ? (shown.dropped, shown.repeated) : (shown.repeated, shown.dropped)
        #expect((passes - 1...passes + 3).contains(Double(slips)))
        #expect(others <= 3)
    }

    @Test("A source with another rhythm than the display loses only the frames there is no refresh for",
          arguments: [24.0, 48, 50, 55, 58, 62, 72, 90], [true, false])
    func anotherRhythm(_ framesPerSecond: Double, _ saysWhenDrawn: Bool) {
        for phase in 0..<8 {
            let mirror = Self.mirror(phase: Double(phase) / 8, seed: UInt64(phase))
            let stream = Stream(seconds: 43, framesPerSecond: framesPerSecond, seed: UInt64(phase + 1)) { max(-0.004, 0.000_59 * $0.normal()) }
            mirror.play(stream, saysWhenDrawn: saysWhenDrawn)
            let shown = mirror.shown(from: Self.settled)
            let tooMany = (framesPerSecond - 59.992) * Double(stream.frames.count - Self.settled) / framesPerSecond
            #expect(abs(Double(shown.dropped) - max(0, tooMany)) <= 2)
            #expect(abs(Double(shown.repeated) - max(0, -tooMany)) <= 3)
            // A refresh and what the frames come unevenly by. Some wait longer until their rhythm is known.
            #expect(mirror.handedOver.allSatisfy {
                $0.time - mirror.arrivals[$0.frame] < ($0.frame < Self.settled ? 0.030 : 0.026)
            })
        }
    }

    @Test("Waiting for the window server costs only the frames that would have come while it was at work a refresh",
          arguments: [WindowServer.Work.light, .heavy])
    func waits(_ work: WindowServer.Work) {
        var added = 0.0
        for phase in 0..<20 {
            func onScreen(knowsDisplay: Bool) -> Double {
                let mirror = Self.mirror(phase: Double(phase) / 20, work: work, seed: UInt64(phase), knowsDisplay: knowsDisplay)
                mirror.play(Stream(seconds: 23, seed: UInt64(phase)) { _ in 0 })
                for (frame, time) in mirror.handedOver { #expect(time - mirror.arrivals[frame] < 0.018) }
                return mirror.shown(from: Self.settled).delay
            }
            added += (onScreen(knowsDisplay: true) - onScreen(knowsDisplay: false)) / 20
        }
        // It takes a picture this long after its start, and frames are there up to 2 ms before that.
        #expect(added < work.latch - work.start + 0.002)
    }

    @Test("A window server that is slow for a few pictures in a row loses none of them",
          arguments: [WindowServer.Work.light, .heavy], [true, false])
    func slowSpells(_ work: WindowServer.Work, _ saysWhenDrawn: Bool) {
        var dropped = 0
        var repeated = 0
        for phase in 0..<16 {
            let mirror = Self.mirror(phase: Double(phase) / 16, work: work, seed: UInt64(phase))
            mirror.server.slowSpells = 0.005
            mirror.play(.uneven(seconds: 63, seed: UInt64(phase + 1)), saysWhenDrawn: saysWhenDrawn)
            let shown = mirror.shown(from: Self.settled)
            #expect(shown.dropped <= 4)
            dropped += shown.dropped
            repeated += shown.repeated
        }
        // In 48,000 frames.
        #expect(max(dropped, repeated) < 20)
    }

    @Test("A window server that is late now and then does not carry the start away")
    func hiccups() throws {
        let mirror = Self.mirror(phase: 0.2)
        mirror.server.hiccups = 0.002
        mirror.play(.uneven(seconds: 1_200, seed: 5))
        let shown = mirror.shown(from: Self.settled)
        // One refresh in 500 is late, which no schedule can help.
        #expect(Double(shown.dropped) * 1_200 / 72_000 < 4)
        #expect(abs(try #require(mirror.start).time - WindowServer.Work.light.start) < 0.001)
    }

    @Test("When the window server gets more to do, frames keep clear of that too after a moment")
    func moreWork() {
        for phase in 0..<16 {
            let mirror = Self.mirror(phase: Double(phase) / 16, seed: UInt64(phase))
            mirror.workFrom[1_200] = .heavy
            mirror.play(.uneven(seconds: 60, seed: UInt64(phase + 1)))
            #expect(mirror.shown(from: 1_200).dropped <= 6)
            #expect(mirror.shown(from: 1_200 + Self.settled, to: 2_400 + Self.settled).dropped <= 2)
        }
    }

    @Test("A second in which the window server has too much to do is over for the frames soon after")
    func tooMuchWork() {
        for phase in 0..<16 {
            func shown(isTooMuch: Bool) -> (during: Mirror.Shown, after: Mirror.Shown) {
                let mirror = Self.mirror(phase: Double(phase) / 16, seed: UInt64(phase))
                if isTooMuch { mirror.workFrom = [1_200: .tooMuch, 1_260: .light] }
                mirror.play(.uneven(seconds: 60, seed: UInt64(phase + 1)))
                return (mirror.shown(from: 1_190, to: 1_270), mirror.shown(from: 1_860))
            }
            let usual = shown(isTooMuch: false)
            let busy = shown(isTooMuch: true)
            #expect(busy.during.dropped <= 6)
            #expect(busy.after.dropped <= 2)
            // Until the start is found again, frames may take a refresh longer than they have to.
            #expect(busy.after.delay < usual.after.delay + 0.001)
        }
    }

    @Test("Nothing is learned from a window that is not drawn because others cover it")
    func covered() {
        let mirror = Self.mirror(phase: 0.2)
        mirror.server.drawsWindow = false
        mirror.play(.uneven(seconds: 10, seed: 5))
        #expect(mirror.start == nil)
        #expect(mirror.handedOver.count > 590)
    }

    @Test("What one mirror learned about a display holds for the next one on it")
    func shared() {
        let first = Self.mirror(phase: 0.2)
        first.play(.uneven(seconds: 23, seed: 5))
        #expect(first.start != nil)
        let second = Self.mirror(phase: 0.2)
        second.starts = first.starts
        second.play(.uneven(seconds: 23, seed: 5))
        #expect(second.shown().dropped <= 2)
    }

    @Test("It does not hold for the same display at another refresh rate")
    func anotherRate() {
        let first = Self.mirror(phase: 0.2, work: .heavy)
        first.play(.uneven(seconds: 23, seed: 5))
        #expect(first.start != nil)
        // At this rate the window server would seem to be at work all the time.
        let second = Self.mirror(phase: 0.2, rate: 119.98)
        second.starts = first.starts
        #expect(second.start == nil)
        second.play(Stream(seconds: 23, seed: 5) { _ in 0 })
        #expect(second.handedOver.count == second.arrivals.count)
        #expect(second.handedOver.allSatisfy { $0.time - second.arrivals[$0.frame] < 0.006 })
    }

    @Test("The display is asked when it refreshes at once, and again after a while if frames come")
    @MainActor
    func follows() async throws {
        let presenter = FramePresenter(pacing: .source, thread: nil)
        var asked = 0
        presenter.follow {
            asked += 1
            return Self.display()
        }
        #expect(asked == 1)
        let start = HostClock.now
        let surface = try Self.surface()
        /// Whether a frame that comes so long after the start makes the presenter ask.
        func asks(after seconds: TimeInterval) async throws -> Bool {
            let before = asked
            let frame = DisplayFrame(surface: surface, sequence: UInt64(seconds * 1_000), sourceTime: seconds)
            for _ in 0..<3 { presenter.present(frame.hold, of: frame, arrival: start + seconds) }
            for _ in 0..<20 where asked == before { try await Task.sleep(for: .milliseconds(2)) }
            #expect(asked <= before + 1)
            return asked > before
        }
        #expect(try await !asks(after: 0.1))
        #expect(try await !asks(after: 1.9))
        #expect(try await asks(after: 60))
    }

    @Test("From a touch on, for as long as the answer to it may be moving, frames are held for a shorter time")
    func touched() {
        let mirror = Self.mirror(knowsDisplay: false)
        mirror.touchedBefore = 600
        mirror.play(Stream(seconds: 20, seed: 9) { 0.012 * $0.unit() })
        func longestHold(_ frames: Range<Int>) -> TimeInterval {
            mirror.handedOver.filter { frames.contains($0.frame) }.map { $0.time - mirror.arrivals[$0.frame] }.max() ?? 0
        }
        #expect(longestHold(300..<600) > 0.010)
        #expect(longestHold(600..<660) < 0.004_001)
        #expect(longestHold(720..<1_200) > 0.010)
    }

    // MARK: Pictures

    private static func surface() throws -> IOSurface { try #require(IOSurface.picture(width: 16, height: 16)) }

    /// One made without a thought for Core Animation.
    private static func plainSurface(width: Int, height: Int, bytesPerRow: Int) throws -> IOSurface {
        try #require(IOSurface(properties: [
            .width: width, .height: height, .bytesPerElement: 4, .bytesPerRow: bytesPerRow, .pixelFormat: 0x4247_5241 as UInt32,
        ]))
    }

    /// Hands over the newest frame `presenter` has.
    private static func show(_ presenter: FramePresenter) {
        var starts: [DisplayTiming.Mode: CompositeStart] = [:]
        guard let picture = presenter.takeDueFrame(at: .infinity, starts: &starts) else { return }
        presenter.show(picture, at: HostClock.now)
    }

    @Test("Every layer shows the picture, also one made later")
    func layers() throws {
        let presenter = FramePresenter(pacing: .none, thread: nil)
        presenter.setDisplay(Self.display())
        let early = presenter.makeLayer()
        #expect(early.picture.contents == nil)
        let first = try Self.surface()
        presenter.present(DisplayFrame(surface: first, sequence: 1))
        #expect(presenter.shownSurface == nil)
        // Nor is there anything else to see of a picture that has not come.
        #expect(early.marker.contents == nil)
        Self.show(presenter)
        #expect(presenter.shownSurface === first)
        #expect(early.picture.contents as? IOSurface === first)
        #expect(early.marker.contents != nil)
        let late = presenter.makeLayer()
        #expect(late.picture.contents as? IOSurface === first)

        let second = try Self.surface()
        presenter.present(DisplayFrame(surface: second, sequence: 2))
        Self.show(presenter)
        #expect(early.picture.contents as? IOSurface === second)
        #expect(late.picture.contents as? IOSurface === second)
    }

    @Test("After the last frame the picture stays, for as long as there is a layer with it")
    func lastPicture() throws {
        let first = try Self.surface()
        let second = try Self.surface()
        weak var released: PictureLayer?
        try autoreleasepool {
            var presenter: FramePresenter? = FramePresenter(pacing: .none, thread: nil)
            let layer = try #require(presenter?.makeLayer())
            presenter?.present(DisplayFrame(surface: first, sequence: 1))
            presenter.map(Self.show)
            presenter?.stop()
            presenter?.present(DisplayFrame(surface: second, sequence: 2))
            presenter.map(Self.show)
            #expect(presenter?.shownSurface === first)
            presenter = nil
            #expect(layer.picture.contents as? IOSurface === first)
            released = layer
            // Core Animation keeps what changed until then.
            CATransaction.flush()
        }
        #expect(released == nil)
    }

    @Test("A picture to begin with is there at once, a copy where Core Animation needs one")
    func firstPicture() throws {
        let first = try Self.surface()
        let presenter = FramePresenter(showing: DisplayFrame(surface: first, sequence: 4), pacing: .none, thread: nil)
        #expect(presenter.makeLayer().picture.contents as? IOSurface === first)
        #expect(first.isInUse)
        let second = try Self.surface()
        presenter.present(DisplayFrame(surface: second, sequence: 5))
        Self.show(presenter)
        #expect(presenter.shownSurface === second)
        #expect(!first.isInUse)

        let unaligned = try Self.plainSurface(width: 5, height: 3, bytesPerRow: 20)
        let copying = FramePresenter(showing: DisplayFrame(surface: unaligned, sequence: 1), pacing: .none, thread: nil)
        #expect(copying.shownSurface != nil && copying.shownSurface !== unaligned)
        #expect(!unaligned.isInUse)
    }

    @Test("A picture fills the layer it was put into, whatever becomes of its size")
    func fills() {
        let presenter = FramePresenter(pacing: .none, thread: nil)
        let host = CALayer()
        host.minificationFilter = .trilinear
        let other = CALayer()
        host.addSublayer(other)
        PictureLayer.set(presenter.makeLayer(), in: host)
        let layer = presenter.makeLayer()
        PictureLayer.set(layer, in: host)
        #expect(host.sublayers == [layer, other])
        #expect(layer.picture.minificationFilter == .trilinear)
        for size in [CGSize(width: 40, height: 90), CGSize(width: 10, height: 20)] {
            host.bounds.size = size
            host.layoutIfNeeded()
            #expect(layer.frame == host.bounds)
            #expect(layer.picture.frame == host.bounds)
            #expect(layer.marker.frame == CGRect(x: size.width / 2, y: size.height / 2, width: 1, height: 1))
        }
        PictureLayer.set(nil, in: host)
        #expect(host.sublayers == [other])
    }

    @Test("A source with a pool gets each surface back once another picture has replaced it")
    func givesSurfacesBack() throws {
        let surfaces = try (0..<4).map { _ in try Self.surface() }
        do {
            let presenter = FramePresenter(pacing: .none, thread: nil)
            for (number, surface) in surfaces[..<3].enumerated() { presenter.present(DisplayFrame(surface: surface, sequence: UInt64(number))) }
            #expect(surfaces.map(\.isInUse) == [true, true, true, false])
            // The newest is shown and the two before it are not wanted any more.
            Self.show(presenter)
            #expect(surfaces.map(\.isInUse) == [false, false, true, false])
            presenter.present(DisplayFrame(surface: surfaces[3], sequence: 3))
            Self.show(presenter)
            #expect(surfaces.map(\.isInUse) == [false, false, false, true])
            presenter.present(DisplayFrame(surface: surfaces[0], sequence: 4))
        }
        #expect(surfaces.allSatisfy { !$0.isInUse })
    }

    @Test("A picture stays as it was while its source draws the next one into the same surface")
    func redrawnInPlace() throws {
        let presenter = FramePresenter(pacing: .none, thread: nil)
        let source = try Self.surface()
        func draw(_ value: UInt8) {
            source.lock(options: [], seed: nil)
            memset(source.baseAddress, Int32(value), source.allocationSize)
            source.unlock(options: [], seed: nil)
        }
        func shown() -> UInt8? { presenter.shownSurface?.baseAddress.load(as: UInt8.self) }
        // Whether it draws in place shows with the second frame.
        for value in 1...2 as ClosedRange<UInt8> {
            draw(value)
            presenter.present(DisplayFrame(surface: source, sequence: UInt64(value)))
            Self.show(presenter)
        }
        #expect(shown() == 2)
        draw(3)
        #expect(shown() == 2)
        presenter.present(DisplayFrame(surface: source, sequence: 3))
        #expect(shown() == 2)
        Self.show(presenter)
        #expect(shown() == 3)
    }

    @Test("A source that draws only into surfaces nobody uses is shown without copies, also when one comes back at once")
    func poolIsNotCopied() throws {
        let surfaces = try (0..<2).map { _ in try Self.surface() }
        let first = DisplayFrame(surface: surfaces[0], sequence: 1)
        let presenter = FramePresenter(showing: first, pacing: .none, thread: nil)
        // The display's stream begins with the frame that is there already.
        presenter.present(first)
        Self.show(presenter)
        #expect(presenter.shownSurface === surfaces[0])
        for sequence in 2..<6 as Range<UInt64> {
            presenter.present(DisplayFrame(surface: surfaces[Int(sequence + 1) % 2], sequence: sequence))
            Self.show(presenter)
            #expect(presenter.shownSurface === surfaces[Int(sequence + 1) % 2])
        }
    }

    @Test("Rows Core Animation cannot show are copied into ones it can")
    func unalignedRows() throws {
        let presenter = FramePresenter(pacing: .none, thread: nil)
        let source = try Self.plainSurface(width: 5, height: 3, bytesPerRow: 20)
        source.lock(options: [], seed: nil)
        for byte in 0..<60 { source.baseAddress.storeBytes(of: UInt8(byte), toByteOffset: byte, as: UInt8.self) }
        source.unlock(options: [], seed: nil)
        presenter.present(DisplayFrame(surface: source, sequence: 1))
        Self.show(presenter)
        let shown = try #require(presenter.shownSurface)
        #expect(shown !== source)
        #expect(shown.bytesPerRow % 64 == 0)
        #expect((shown.width, shown.height) == (5, 3))
        for row in 0..<3 {
            #expect(shown.baseAddress.load(fromByteOffset: row * shown.bytesPerRow + 19, as: UInt8.self) == UInt8(row * 20 + 19))
        }
    }

    /// What a source may say about its surface: nothing, or as simulators do, Display P3 in any case.
    @Test("Colours are the ones the display means, on a wide-gamut screen too, whatever the surface says of itself",
          .enabled(if: MTLCreateSystemDefaultDevice() != nil, "Needs a GPU"), arguments: [nil, "P3_D65"])
    func colours(primaries: String?) throws {
        // The blue of iOS's buttons.
        let source = try Self.plainSurface(width: 16, height: 16, bytesPerRow: 64)
        source.lock(options: [], seed: nil)
        source.baseAddress.withMemoryRebound(to: UInt32.self, capacity: 256) { $0.update(repeating: 0xFF00_88FF, count: 256) }
        source.unlock(options: [], seed: nil)
        if let primaries {
            IOSurfaceSetValue(unsafeBitCast(source, to: IOSurfaceRef.self), "IOSurfaceColorPrimaries" as CFString, primaries as CFString)
        }
        func seen(colorSpaceName: String?) throws -> [UInt8] {
            let presenter = FramePresenter(showing: DisplayFrame(surface: source, sequence: 1), colorSpaceName: colorSpaceName, pacing: .none, thread: nil)
            return try Self.pixel(of: presenter.makeLayer(), on: CGColorSpace(name: CGColorSpace.displayP3)!)
        }
        let sRGB = try seen(colorSpaceName: nil)
        #expect(zip(sRGB, [59, 134, 247]).allSatisfy { abs(Int($0) - $1) <= 2 }, "\(sRGB)")
        #expect(try seen(colorSpaceName: CGColorSpace.displayP3 as String) == [0, 136, 255])
    }

    /// The red, green and blue of a layer's middle, drawn by Core Animation for a screen with these colours.
    private static func pixel(of layer: CALayer, on screen: CGColorSpace) throws -> [UInt8] {
        let device = try #require(MTLCreateSystemDefaultDevice())
        let queue = try #require(device.makeCommandQueue())
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: 16, height: 16, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        let texture = try #require(device.makeTexture(descriptor: descriptor))
        let renderer = CARenderer(mtlTexture: texture, options: [kCARendererColorSpace: screen, kCARendererMetalCommandQueue: queue])
        layer.frame = CGRect(x: 0, y: 0, width: 16, height: 16)
        renderer.layer = layer
        renderer.bounds = layer.frame
        CATransaction.flush()
        renderer.beginFrame(atTime: CACurrentMediaTime(), timeStamp: nil)
        renderer.addUpdate(renderer.bounds)
        renderer.render()
        renderer.endFrame()
        let done = try #require(queue.makeCommandBuffer())
        done.commit()
        done.waitUntilCompleted()
        var pixel: [UInt8] = [0, 0, 0, 0]
        texture.getBytes(&pixel, bytesPerRow: 64, from: MTLRegionMake2D(8, 8, 1, 1), mipmapLevel: 0)
        return [pixel[2], pixel[1], pixel[0]]
    }

    // MARK: The thread

    @Test("Frames are handed over from the presentation thread, each at its time")
    func thread() async throws {
        let presenter = FramePresenter()
        let layer = presenter.makeLayer()
        let surfaces = try (0..<4).map { _ in try Self.surface() }
        let (handOvers, continuation) = AsyncStream.makeStream(of: FramePresenter.HandOver.self)
        presenter.onHandOver { continuation.yield($0) }
        var iterator = handOvers.makeAsyncIterator()
        for (number, surface) in surfaces.enumerated() {
            let sent = HostClock.now
            presenter.present(DisplayFrame(surface: surface, sequence: UInt64(number), sourceTime: sent))
            let handOver = try #require(await iterator.next())
            #expect(handOver.sequence == UInt64(number))
            #expect(handOver.arrival >= sent && handOver.due >= handOver.arrival && handOver.start >= handOver.due)
            #expect(handOver.end >= handOver.start)
            #expect(presenter.shownSurface === surface)
        }
        #expect(layer.picture.contents as? IOSurface === surfaces.last)
        presenter.onHandOver(nil)
        presenter.stop()
    }
}
