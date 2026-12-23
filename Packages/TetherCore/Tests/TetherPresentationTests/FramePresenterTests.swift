import Foundation
import IOSurface
import Metal
import QuartzCore
import Testing
import TetherCore

@testable import TetherPresentation

/// A window server that makes a picture for each refresh of the display. It takes what is handed over until
/// shortly after the refresh before, starts to draw a little later, and lets go of the surfaces that were
/// replaced then. One that it never took is free as soon as it learns of that.
final class WindowServer {
    struct Work {
        /// Until how many seconds after a refresh it takes what is handed over, and how much that differs from
        /// one to the next.
        var deadline: TimeInterval
        var spread: TimeInterval
        /// It makes a picture for one in so many refreshes.
        var refreshes = 1
        /// How much later the deadline is for every other refresh.
        var other: TimeInterval = 0

        static let usual = Work(deadline: 0.000_45, spread: 0.000_05)
        /// More than it can do in a refresh.
        static let tooMuch = Work(deadline: 0.001_5, spread: 0.000_3, refreshes: 2)
    }

    private struct Update {
        /// Before all times when it makes no picture for this refresh.
        var deadline: TimeInterval
        var start: TimeInterval
    }

    let display: DisplayTiming
    var work: Work
    /// The share of refreshes for which it is a few milliseconds late, and for which it makes no picture.
    var late = 0.0
    var skipped = 0.0
    /// How long after the deadline it starts, and how much longer it keeps the surfaces.
    var starts: TimeInterval = 0.000_6
    var keeps: TimeInterval = 0
    /// Whether it draws the window at all: it does not when other windows cover it.
    var drawsWindow = true

    private var random: Random
    private var chance = Random(seed: 1)
    private var updates: [Update] = []
    private let first: Double
    private var held: [(surface: IOSurface, until: TimeInterval)] = []
    /// The last refresh something was handed over for.
    private var newest = 0
    /// The refreshes for which it is awake whatever is handed over, as something moves.
    private var awake: ClosedRange<Int> = 0...0

    init(display: DisplayTiming, work: Work, from time: TimeInterval, seed: UInt64) {
        self.display = display
        self.work = work
        random = Random(seed: seed &+ 1_000)
        first = ((time - display.refresh) / display.interval).rounded(.down) - 1
    }

    func refresh(_ number: Int) -> TimeInterval {
        display.refresh + (first + Double(number)) * display.interval
    }

    private func update(_ number: Int) -> Update {
        while updates.count <= number {
            let delay = random.unit() < late ? 0.001 + 0.005 * random.unit() : 0
            let usual = work.deadline + (updates.count.isMultiple(of: 2) ? 0 : work.other) + work.spread * random.normal()
            let deadline = refresh(updates.count) + usual + delay
            let isSkipped = random.unit() < skipped || !updates.count.isMultiple(of: work.refreshes)
            updates.append(Update(deadline: isSkipped ? -.infinity : deadline, start: deadline + max(0, starts + 0.000_1 * random.normal())))
        }
        return updates[number]
    }

    /// Something is handed over. The number of the refresh after which it makes a picture with that.
    func take(at time: TimeInterval) -> Int {
        func next(from number: Int) -> Int { (number...).first { update($0).deadline >= time }! }
        var number = next(from: max(newest, Int((time - refresh(0)) / display.interval) - 1))
        // While there is nothing to do it sleeps, and then every second time or so it is too late for what comes last.
        if number > newest, !awake.contains(number), time > refresh(number) - 0.000_15, chance.unit() < 0.45 { number = next(from: number + 1) }
        newest = number
        return number
    }

    /// Something moves until `end`, starting with the picture for this refresh.
    func move(from number: Int, until end: TimeInterval) {
        let last = Int((end - refresh(0)) / display.interval)
        awake = awake.contains(number) ? awake.lowerBound...last : number + 1...last
    }

    /// Another surface took the place of one that had been on a layer since the picture for refresh `old`.
    func replace(_ surface: IOSurface, of old: Int, for new: Int, at time: TimeInterval) {
        let isTaken = drawsWindow && old < new
        held.append((surface, isTaken ? update(new).start + keeps : time + 0.000_15 * chance.unit()))
    }

    /// For how many refreshes it has made no picture.
    var leftOut: Int { updates.count { $0.deadline < 0 } }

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
    private(set) var arrivals: [TimeInterval] = []
    /// How often the thread came to see whether a frame could be handed over.
    private(set) var looks = 0
    /// The number of each frame handed over, when, and the refresh after which the window server took it.
    private(set) var handedOver: [(frame: Int, time: TimeInterval, taken: Int)] = []
    /// When the window server was asked to stay awake.
    private(set) var calls: [TimeInterval] = []

    private let layer: PictureLayer
    private var marker: (surface: IOSurface, taken: Int)?
    private let surfaces = (0..<16).map { _ in
        IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32])!
    }

    /// How much the window server has to do from the frame with this number on.
    var workFrom: [Int: WindowServer.Work] = [:]
    /// Someone touches the device just before each of these frames comes.
    var touched = 0..<0
    /// The window is on no display any more just before this frame comes.
    var leavesDisplayBefore: Int?

    init(server: WindowServer, knowsDisplay: Bool) {
        self.server = server
        layer = presenter.makeLayer()
        if knowsDisplay { presenter.setDisplay(server.display) }
    }

    /// - Parameter saysWhenDrawn: Whether the frames come with the time the device drew them.
    func play(_ stream: Stream, saysWhenDrawn: Bool = true) {
        Self.play([(self, stream)], saysWhenDrawn: saysWhenDrawn)
    }

    /// Plays a stream on each of some mirrors at the same time.
    static func play(_ streams: [(mirror: Mirror, stream: Stream)], saysWhenDrawn: Bool = true) {
        let mirrors = streams.map(\.mirror)
        let frames = streams.flatMap { mirror, stream in stream.frames.map { (mirror, $0) } }.sorted { $0.1.arrival < $1.1.arrival }
        for (mirror, frame) in frames {
            run(mirrors, until: frame.arrival)
            mirror.receive(frame, saysWhenDrawn: saysWhenDrawn)
        }
        run(mirrors, until: .infinity)
    }

    private func receive(_ frame: Stream.Frame, saysWhenDrawn: Bool) {
        let number = arrivals.count
        if let work = workFrom[number] { server.work = work }
        if touched.contains(number) { presenter.inputOccurred(at: frame.arrival) }
        if leavesDisplayBefore == number { presenter.setDisplay(nil) }
        let picture = DisplayFrame(surface: surfaces[number % surfaces.count], sequence: UInt64(number), sourceTime: saysWhenDrawn ? frame.source : nil)
        presenter.present(picture.hold, of: picture, arrival: frame.arrival)
        arrivals.append(frame.arrival)
    }

    private var now = 0.0
    /// Whether the thread would come back at once, again and again.
    private var spins = false

    /// The thread comes whenever one of the presenters wants it to.
    private static func run(_ mirrors: [Mirror], until end: TimeInterval) {
        func next(_ mirror: Mirror) -> TimeInterval { mirror.spins ? .infinity : mirror.presenter.nextTime ?? .infinity }
        while let mirror = mirrors.min(by: { next($0) < next($1) }), case let due = next(mirror), due <= end, due < .infinity {
            mirror.handOver(at: due)
        }
    }

    private func handOver(at due: TimeInterval) {
        // Like the thread, which does not come twice at the same time.
        let time = max(due, now + 0.000_001)
        now = time
        looks += 1
        server.advance(to: time)
        defer {
            spins = presenter.nextTime.map { $0 <= time } ?? false
            #expect(!spins)
        }
        guard let picture = presenter.takeDueFrame(at: time) else { return }
        // What a frame waits for the window server ends as soon as that is of no more use.
        if picture.skipped == 0, time > max(picture.time, picture.latest, handedOver.last?.time ?? 0) + 0.000_01 {
            Issue.record("Frame \(picture.sequence) waited for too long")
        }
        presenter.show(picture, at: time)
        #expect(layer.picture.contents as? IOSurface === picture.hold.surface)
        let taken = server.take(at: time)
        if let new = layer.marker.contents as? IOSurface, new !== marker?.surface {
            new.incrementUseCount()
            if let marker { server.replace(marker.surface, of: marker.taken, for: taken, at: time) }
            marker = (new, taken)
        }
        if let motion = layer.marker.animationKeys()?.first.flatMap(layer.marker.animation(forKey:)) {
            server.move(from: taken, until: time + motion.duration)
            layer.marker.removeAllAnimations()
            calls.append(time)
        }
        handedOver.append((Int(picture.sequence), time, taken))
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
        /// How long ago the frame that is on the display arrived, on average over the refreshes. Unlike the
        /// delay, it is no shorter when some frames never get there.
        var age = 0.0

        /// How many of 1,200 were lost, or shown twice.
        var missed: Double { Double(max(dropped, repeated)) * 1_200 / Double(refreshes.count + dropped) }
    }

    /// What the display showed of the frames from `first` on.
    func shown(from first: Int = 0, to last: Int = .max) -> Shown {
        var result = Shown()
        var newest = -1
        var refresh = 0
        /// Until this refresh the display goes on showing the newest frame.
        func show(until end: Int) {
            defer { refresh = end }
            guard newest >= first, newest <= last, end > refresh else { return }
            result.refreshes.append(end - refresh)
            result.repeated += end - refresh - 1
            result.delay += server.refresh(refresh + 1) - arrivals[newest]
            for number in refresh..<end { result.age += server.refresh(number + 1) - arrivals[newest] }
        }
        for (number, handOver) in handedOver.enumerated() {
            // One handed over later may still take its place.
            guard number + 1 == handedOver.count || handedOver[number + 1].taken > handOver.taken else { continue }
            show(until: handOver.taken)
            if handOver.frame >= first, handOver.frame <= last { result.dropped += handOver.frame - max(newest, first - 1) - 1 }
            newest = handOver.frame
        }
        result.delay /= Double(max(result.refreshes.count, 1))
        result.age /= Double(max(result.refreshes.reduce(0, +), 1))
        return result
    }
}

@Suite("Frame presenter")
struct FramePresenterTests {
    /// Frames before this one are the time it takes to know the source.
    private static let settled = 180

    private static func display(phase: Double = 0, rate: Double = 59.992) -> DisplayTiming {
        DisplayTiming(id: 7, refresh: 100 + phase / rate, interval: 1 / rate)
    }

    private static func mirror(
        phase: Double = 0, rate: Double = 59.992, work: WindowServer.Work = .usual, seed: UInt64 = 1, knowsDisplay: Bool = true
    ) -> Mirror {
        let server = WindowServer(display: display(phase: phase, rate: rate), work: work, from: 100, seed: seed)
        return Mirror(server: server, knowsDisplay: knowsDisplay)
    }

    private static func mean(_ values: [Double]) -> Double { values.reduce(0, +) / Double(values.count) }

    /// What became of a stream whose frames come at each of some times of the refresh, handed over as they
    /// are due and with a display to keep in step with.
    private struct Compared {
        var without: [Mirror.Shown] = []
        var with: [Mirror.Shown] = []

        func missed(_ shown: KeyPath<Compared, [Mirror.Shown]>) -> [Double] { self[keyPath: shown].map(\.missed) }
        /// The most of 1,200 frames that were lost, or shown twice, with it.
        var worst: Double { missed(\.with).max() ?? .infinity }
        /// How much older the picture on the display is with it, on average.
        var added: TimeInterval { mean(with.map(\.age)) - mean(without.map(\.age)) }
    }

    private static func compare(phases: Int, saysWhenDrawn: Bool = true, isTouched: Bool = false, stream: (UInt64) -> Stream,
                                mirror: (_ phase: Double, _ seed: UInt64, _ knowsDisplay: Bool) -> Mirror) -> Compared {
        var result = Compared()
        for phase in 0..<phases {
            let stream = stream(UInt64(phase + 1))
            func shown(knowsDisplay: Bool) -> Mirror.Shown {
                let mirror = mirror(Double(phase) / Double(phases), UInt64(phase), knowsDisplay)
                if isTouched { mirror.touched = 0..<Int.max }
                mirror.play(stream, saysWhenDrawn: saysWhenDrawn)
                return mirror.shown(from: settled)
            }
            result.without.append(shown(knowsDisplay: false))
            result.with.append(shown(knowsDisplay: true))
        }
        return result
    }

    // MARK: The window server

    @Test("At most 2 of 1,200 frames are lost or stay for two refreshes, wherever in the refresh they come", arguments: [59.992, 60.008])
    func keepsClear(_ rate: Double) {
        let compared = Self.compare(phases: 64, stream: { .uneven(seconds: 23, seed: $0) }) { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, rate: rate, seed: seed, knowsDisplay: knowsDisplay)
        }
        #expect(Self.mean(compared.missed(\.without)) > 5)
        #expect(Self.mean(compared.missed(\.with)) < 0.5)
        #expect(compared.worst <= 2)
        #expect(compared.added < 0.000_8)
    }

    @Test("Frames of a source that does not say when it drew them keep clear of the deadline too, also when they come very unevenly",
          arguments: [(0.000_1, 5.0, 0.5, 2.0), (0.000_6, 15, 0.5, 2), (0.001, 30, 1, 5)])
    func keepsClearWithoutSourceTimes(_ unevenness: Double, _ without: Double, _ with: Double, _ worst: Double) {
        let compared = Self.compare(phases: 32, saysWhenDrawn: false) {
            Stream(seconds: 23, seed: $0) { max(-0.004, unevenness * $0.normal()) }
        } mirror: { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, rate: seed.isMultiple(of: 2) ? 59.992 : 60.008, seed: seed, knowsDisplay: knowsDisplay)
        }
        #expect(Self.mean(compared.missed(\.without)) > without)
        #expect(Self.mean(compared.missed(\.with)) < with)
        #expect(compared.worst < worst + 0.5)
    }

    @Test("Hardly a frame is lost either when the window server takes them until later than it usually does, or not as long",
          arguments: [0.000_2, 0.000_8, 0.001_5, 0.003, 0.005, 0.008], [true, false])
    func anotherDeadline(_ deadline: TimeInterval, _ saysWhenDrawn: Bool) {
        Self.expectHardlyALoss(WindowServer.Work(deadline: deadline, spread: 0.000_05), saysWhenDrawn: saysWhenDrawn)
    }

    @Test("Nor when that is at another time for each refresh, or for every other one",
          arguments: [WindowServer.Work(deadline: 0.003_5, spread: 0.000_4), .init(deadline: 0.000_45, spread: 0.000_05, other: 0.003)], [true, false])
    func anotherDeadlineEachTime(_ work: WindowServer.Work, _ saysWhenDrawn: Bool) {
        Self.expectHardlyALoss(work, saysWhenDrawn: saysWhenDrawn)
    }

    private static func expectHardlyALoss(_ work: WindowServer.Work, saysWhenDrawn: Bool) {
        let compared = compare(phases: 24, saysWhenDrawn: saysWhenDrawn, stream: { .uneven(seconds: 43, seed: $0) }) { phase, seed, knowsDisplay in
            mirror(phase: phase, work: work, seed: seed, knowsDisplay: knowsDisplay)
        }
        #expect(mean(compared.missed(\.without)) > 8)
        #expect(mean(compared.missed(\.with)) < 0.5)
        #expect(compared.worst <= 2)
        // The frames that would have been lost are on the display, each for its refresh.
        #expect(mean(compared.with.map(\.age)) < 0.027_5)
    }

    @Test("Frames that come more rarely than the display refreshes are on it equally long",
          arguments: [(30, 59.992), (30, 119.98), (60, 119.98)], [true, false])
    func slowerThanDisplay(_ rates: (source: Double, display: Double), _ saysWhenDrawn: Bool) {
        let (framesPerSecond, rate) = rates
        let usual = Int((rate / framesPerSecond).rounded())
        let compared = Self.compare(phases: 32, saysWhenDrawn: saysWhenDrawn) {
            Stream(seconds: 43, framesPerSecond: framesPerSecond, seed: $0) { max(-0.004, 0.000_59 * $0.normal()) }
        } mirror: { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, rate: rate, seed: seed, knowsDisplay: knowsDisplay)
        }
        func uneven(_ shown: [Mirror.Shown]) -> Double {
            Self.mean(shown.map { shown in Double(shown.refreshes.count { $0 != usual }) * 1_200 / Double(shown.refreshes.count) })
        }
        // The two rates are not quite multiples of each other, and one refresh has to go now and then.
        let slips = abs(rate - framesPerSecond * Double(usual)) / framesPerSecond * 1_200
        #expect(uneven(compared.without) > 10)
        #expect(uneven(compared.with) < slips + 1.5)
    }

    @Test("A device and a display with slightly different rates slip once each time they pass each other",
          arguments: [59.85, 59.95, 60.05, 60.15], [true, false])
    func slips(_ rate: Double, _ saysWhenDrawn: Bool) {
        let mirror = Self.mirror(phase: 0.3, rate: rate)
        mirror.play(.uneven(seconds: 200, seed: 8), saysWhenDrawn: saysWhenDrawn)
        let shown = mirror.shown(from: Self.settled)
        // 0.05 Hz apart: ten refreshes too few or too many in 200 seconds.
        let passes = (abs(rate - 60) * 200).rounded()
        let (slips, others) = rate < 60 ? (shown.dropped, shown.repeated) : (shown.repeated, shown.dropped)
        #expect((passes - 1...passes + 3).contains(Double(slips)))
        #expect(others <= 3)
    }

    @Test("A source with another rhythm than the display loses only the frames there is no refresh for",
          arguments: [24.0, 48, 50, 55, 58, 62, 72, 90, 120], [true, false])
    func anotherRhythm(_ framesPerSecond: Double, _ saysWhenDrawn: Bool) {
        for phase in 0..<8 {
            let mirror = Self.mirror(phase: Double(phase) / 8, seed: UInt64(phase))
            let stream = Stream(seconds: 43, framesPerSecond: framesPerSecond, seed: UInt64(phase + 1)) { max(-0.004, 0.000_59 * $0.normal()) }
            mirror.play(stream, saysWhenDrawn: saysWhenDrawn)
            let shown = mirror.shown(from: Self.settled)
            let tooMany = (framesPerSecond - 59.992) * Double(stream.frames.count - Self.settled) / framesPerSecond
            #expect(abs(Double(shown.dropped) - max(0, tooMany)) <= 2)
            #expect(abs(Double(shown.repeated) - max(0, -tooMany)) <= 3)
        }
    }

    @Test("Frames are handed over when they are due, but for those due around the deadline, and hardly more of them when some are held up",
          arguments: [(0.0, 0.000_6, 6.0...8.5), (0.015, 0.001_2, 8.0...10.5)])
    func waits(_ heldUp: Double, _ before: TimeInterval, _ share: ClosedRange<Double>) {
        var waited = 0
        var elsewhere = 0
        var frames = 0
        for phase in 0..<64 {
            let stream = Stream(seconds: 13, seed: UInt64(phase)) { $0.unit() < heldUp ? 0.005 + 0.005 * $0.unit() : 0 }
            func handOvers(knowsDisplay: Bool) -> [(frame: Int, time: TimeInterval, taken: Int)] {
                let mirror = Self.mirror(phase: Double(phase) / 64, seed: UInt64(phase), knowsDisplay: knowsDisplay)
                mirror.play(stream)
                return mirror.handedOver.filter { $0.frame >= Self.settled }
            }
            let display = Self.display(phase: Double(phase) / 64)
            for (without, with) in zip(handOvers(knowsDisplay: false), handOvers(knowsDisplay: true)) {
                /// How long after the deadline it is due, or before that when negative.
                let place = (display.phase(of: without.time) - 0.000_45).closestToZero(modulo: display.interval)
                frames += 1
                guard with.time > without.time + 0.000_01 else { continue }
                waited += 1
                // From the first time that is too close to it until the frame before is taken.
                if place < -before || place + with.time - without.time > 0.001_3 { elsewhere += 1 }
            }
        }
        // As many as are due in those one and a half of its 16.7 milliseconds, or two.
        #expect(share.contains(Double(waited) / Double(frames) * 100))
        // One that is held up may come just when the window server falls asleep, and the next one waits for it.
        #expect(elsewhere <= (heldUp > 0 ? 3 : 0))
    }

    @Test("The window server is kept awake while frames come shortly before its deadline, and at no other time",
          arguments: [(-0.006, false), (-0.002, false), (-0.001, true), (-0.000_4, true), (0, true), (0.000_5, false), (0.001_5, false), (0.006, false)])
    func keepsServerAwake(_ place: TimeInterval, _ isNear: Bool) {
        /// 60 seconds of a device whose frames come at that time of each refresh.
        func calls(framesPerSecond: Double = 60, seconds: Double = 60, saysWhenDrawn: Bool = true, knowsDisplay: Bool = true) -> [TimeInterval] {
            let mirror = Self.mirror(phase: (0.010 - place) * 60, rate: 60, knowsDisplay: knowsDisplay)
            mirror.play(Stream(seconds: seconds, framesPerSecond: framesPerSecond, seed: 1, clockDrift: 0) { _ in 0 }, saysWhenDrawn: saysWhenDrawn)
            return mirror.calls
        }
        for saysWhenDrawn in [true, false] {
            let calls = calls(saysWhenDrawn: saysWhenDrawn)
            guard isNear else {
                #expect(calls.isEmpty)
                continue
            }
            #expect((calls.first ?? .infinity) < 100.1 && (calls.last ?? 0) > 159.5)
            // Each one long before the last is over, and not with every frame.
            #expect(zip(calls, calls.dropFirst()).allSatisfy { (0.2..<0.3).contains($1 - $0) })
            #expect(PictureLayer.staysAwake > 0.4)
        }
        // There is no rhythm to miss in a frame now and then, nor a deadline without a display.
        #expect(calls(framesPerSecond: 1).isEmpty)
        #expect(calls(knowsDisplay: false).isEmpty)
    }

    @Test("It is also kept awake while frames come for every refresh of a display faster than 60 Hz, at whatever time of it",
          arguments: [(120.0, 120.0, true), (120, 90, true), (90, 90, true), (60, 120, false), (120, 60, false), (60, 60, false)])
    func keepsServerAwakeForEveryRefresh(_ rate: Double, _ framesPerSecond: Double, _ isAwake: Bool) {
        for (saysWhenDrawn, place) in [(true, 0.002), (true, 0.004), (false, 0.002), (false, 0.004)] {
            let mirror = Self.mirror(phase: (0.010 - place) * rate, rate: rate)
            // The first ten seconds at that rate, and the others at half of it, at the same times of the refresh.
            var number = 0.0
            mirror.play(Stream(seconds: 20, framesPerSecond: framesPerSecond, seed: 1, clockDrift: 0, pause: { _ in
                number += 1
                return number <= 10 * framesPerSecond ? 0 : 1 / framesPerSecond
            }) { _ in 0 }, saysWhenDrawn: saysWhenDrawn)
            guard isAwake else {
                #expect(mirror.calls.isEmpty)
                continue
            }
            #expect((mirror.calls.first ?? .infinity) < 100.2 && (109.5..<110.1).contains(mirror.calls.last ?? 0))
            #expect(zip(mirror.calls, mirror.calls.dropFirst()).allSatisfy { (0.2..<0.3).contains($1 - $0) })
        }
    }

    @Test("When frames that came shortly before the deadline are over, so is that, whatever comes now and then")
    func letsServerSleep() {
        let mirror = Self.mirror(phase: 0.6, rate: 60)
        var number = 0
        mirror.play(Stream(seconds: 6, seed: 1, clockDrift: 0, pause: { _ in
            number += 1
            return number < 300 ? 0 : 1
        }) { _ in 0 })
        // A frame a second for a minute after the first five seconds.
        #expect((mirror.arrivals.last ?? 0) > 150)
        #expect((mirror.calls.first ?? .infinity) < 100.1 && (104.5..<105.1).contains(mirror.calls.last ?? 0))
    }

    @Test("A window server that is a few milliseconds late now and then loses no frame", arguments: [true, false])
    func late(_ saysWhenDrawn: Bool) {
        let compared = Self.compare(phases: 16, saysWhenDrawn: saysWhenDrawn, stream: { .uneven(seconds: 63, seed: $0) }) { phase, seed, knowsDisplay in
            let mirror = Self.mirror(phase: phase, seed: seed, knowsDisplay: knowsDisplay)
            mirror.server.late = 0.02
            return mirror
        }
        // In 57,600 frames, of which 1,150 came for a refresh the window server was late for.
        #expect(compared.without.reduce(0) { $0 + $1.dropped } > 400)
        #expect(compared.with.reduce(0) { $0 + $1.dropped } < 20)
        // What it costs to keep clear of the deadline: how early a frame has to be there, more so when it is
        // left to guess in which rhythm they come.
        #expect(compared.added < (saysWhenDrawn ? 0.000_8 : 0.002_3))
    }

    @Test("A window server that leaves out a refresh costs one frame each time, and carries nothing away",
          arguments: [true, false])
    func skipped(_ saysWhenDrawn: Bool) {
        for phase in 0..<8 {
            let mirror = Self.mirror(phase: Double(phase) / 8, seed: UInt64(phase))
            mirror.server.skipped = 0.01
            mirror.play(.uneven(seconds: 200, seed: UInt64(phase + 1)), saysWhenDrawn: saysWhenDrawn)
            #expect(mirror.server.leftOut > 90)
            #expect(abs(mirror.shown().dropped - mirror.server.leftOut) <= 5)
        }
    }

    @Test("A wait in vain now and then, when it leaves out a refresh, is no reason not to wait when it is late", arguments: [true, false])
    func skippedAndLate(_ saysWhenDrawn: Bool) {
        var lost = 0
        for phase in 0..<16 {
            let mirror = Self.mirror(phase: Double(phase) / 16, seed: UInt64(phase))
            mirror.server.skipped = 0.01
            mirror.server.late = 0.02
            mirror.play(.uneven(seconds: 63, seed: UInt64(phase + 1)), saysWhenDrawn: saysWhenDrawn)
            lost += mirror.shown().dropped - mirror.server.leftOut
        }
        // In 60,480 frames, of which 1,200 came for a refresh the window server was late for.
        #expect(lost < 40)
    }

    @Test("When the window server gets more to do, or less, or is stuck for a moment, frames are on time again after a few",
          arguments: [true, false])
    func moreWork(_ isTouched: Bool) {
        let much = WindowServer.Work(deadline: 0.005, spread: 0.000_3)
        var stuck = WindowServer.Work.usual
        stuck.refreshes = 4
        for (number, works) in [[1_200: much], [0: much, 1_200: .usual], [1_200: stuck, 1_204: .usual]].enumerated() {
            var dropped: [Int] = []
            for phase in 0..<32 {
                let mirror = Self.mirror(phase: Double(phase) / 32, seed: UInt64(phase))
                mirror.workFrom = works
                if isTouched { mirror.touched = 0..<Int.max }
                mirror.play(.uneven(seconds: 40, seed: UInt64(phase + 1)))
                dropped.append(mirror.shown(from: 1_190, to: 1_320).dropped)
                // It is known by the frame before how long the window server takes: at most 6 ms after the refresh,
                // for which some of them have to wait when it has much to do.
                let waited = mirror.handedOver.filter { (1_206..<1_320).contains($0.frame) }.map { $0.time - mirror.arrivals[$0.frame] }
                #expect(waited.count { $0 > (number == 0 ? 0.011 : 0.005) } < 3)
            }
            // While it is stuck, four or five frames each time.
            #expect((dropped.max() ?? .max) <= (number == 2 ? 7 : 3))
            #expect(dropped.reduce(0, +) <= (number == 2 ? 150 : 4))
        }
    }

    @Test("When the device draws at other times all of a sudden, or after a pause, frames keep clear of the deadline soon after",
          arguments: [true, false], [true, false])
    func restarts(_ saysWhenDrawn: Bool, _ isTouched: Bool) {
        // Every two seconds or so, half a refresh later than it would, or half a second.
        let compared = Self.compare(phases: 16, saysWhenDrawn: saysWhenDrawn, isTouched: isTouched) {
            Stream(seconds: 63, seed: $0, pause: { $0.unit() < 1 / 120 ? ($0.unit() < 0.5 ? 0.5 : 30.5) / 60 : 0 }) { max(-0.004, 0.000_59 * $0.normal()) }
        } mirror: { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, seed: seed, knowsDisplay: knowsDisplay)
        }
        // In 57,600 frames, with 500 such changes.
        #expect(compared.without.reduce(0) { $0 + $1.dropped } > 250)
        #expect(compared.with.reduce(0) { $0 + $1.dropped } < 100)
        #expect(compared.added < 0.002_5)
    }

    @Test("Frames that were held up do not keep the others from their rhythm", arguments: [true, false])
    func stragglers(_ isTouched: Bool) {
        // One frame in a hundred takes 8 to 12 ms longer.
        let compared = Self.compare(phases: 16, saysWhenDrawn: false, isTouched: isTouched) {
            Stream(seconds: 63, seed: $0) { max(-0.004, 0.000_59 * $0.normal()) + ($0.unit() < 0.01 ? 0.008 + 0.004 * $0.unit() : 0) }
        } mirror: { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, seed: seed, knowsDisplay: knowsDisplay)
        }
        // In 57,600 frames, of which 576 were held up and half of those came too late for their refresh.
        #expect(compared.without.reduce(0) { $0 + $1.dropped } > 700)
        #expect(compared.with.reduce(0) { $0 + $1.dropped } < 450)
        #expect(compared.added < 0.002_5)
    }

    @Test("It takes few looks to see that the window server has taken a frame, also when it cannot keep up",
          arguments: [(WindowServer.Work.usual, 2.0), (.init(deadline: 0.003, spread: 0.000_1), 6), (.tooMuch, 4)], [59.992, 119.98])
    func looks(_ work: (server: WindowServer.Work, atMost: Double), _ rate: Double) {
        for phase in 0..<8 {
            let mirror = Self.mirror(phase: Double(phase) / 8, rate: rate, work: work.server, seed: UInt64(phase))
            mirror.play(.uneven(seconds: 60, seed: UInt64(phase + 1)))
            #expect(Double(mirror.looks) < work.atMost * Double(mirror.arrivals.count))
        }
    }

    @Test("A second in which the window server has too much to do is over for the frames soon after")
    func tooMuchWork() {
        var added = 0.0
        for phase in 0..<16 {
            func shown(isTooMuch: Bool) -> (during: Mirror.Shown, after: Mirror.Shown) {
                let mirror = Self.mirror(phase: Double(phase) / 16, seed: UInt64(phase))
                if isTooMuch { mirror.workFrom = [1_200: .tooMuch, 1_260: .usual] }
                mirror.play(.uneven(seconds: 60, seed: UInt64(phase + 1)))
                return (mirror.shown(from: 1_190, to: 1_270), mirror.shown(from: 1_290))
            }
            let usual = shown(isTooMuch: false)
            let busy = shown(isTooMuch: true)
            // Half of the pictures of that second.
            #expect((28...33).contains(busy.during.dropped))
            #expect(busy.after.dropped <= 2)
            added += (busy.after.age - usual.after.age) / 16
        }
        #expect(added < 0.000_5)
    }

    @Test("A window that is not drawn because others cover it gets its frames without a wait for that")
    func covered() {
        func handedOver(knowsDisplay: Bool) -> [TimeInterval] {
            let mirror = Self.mirror(phase: 0.2, knowsDisplay: knowsDisplay)
            mirror.server.drawsWindow = false
            mirror.play(.uneven(seconds: 10, seed: 5))
            #expect(mirror.handedOver.count == mirror.arrivals.count)
            return mirror.handedOver.map(\.time)
        }
        let (free, watched) = (handedOver(knowsDisplay: false), handedOver(knowsDisplay: true))
        #expect(zip(free, watched).allSatisfy { abs($0 - $1) < 0.000_01 })
    }

    @Test("When the window leaves its display while a frame waits for the window server, that is over")
    func leavesDisplay() {
        for phase in 0..<8 {
            // It cannot keep up, and still holds the frame before when the next one comes.
            let mirror = Self.mirror(phase: Double(phase) / 8, work: .tooMuch)
            mirror.leavesDisplayBefore = 20 + phase % 2
            mirror.play(.uneven(seconds: 2, seed: 5))
            #expect(mirror.handedOver.count == mirror.arrivals.count)
        }
    }

    @Test("When the window server lets go of what it showed too late to say when it took it, frames do not wait for that")
    func letsGoLate() {
        func looks(_ keeps: TimeInterval) -> Double {
            let mirror = Self.mirror(phase: 0.2)
            mirror.server.keeps = keeps
            mirror.play(.uneven(seconds: 63, seed: 5))
            let waits = zip(mirror.handedOver, mirror.arrivals).map { $0.time - $1 }
            #expect(waits.reduce(0, +) / Double(waits.count) < 0.002)
            return Double(mirror.looks) / Double(mirror.arrivals.count)
        }
        #expect(looks(0) < 2)
        #expect(looks(0.017) < 3)
    }

    @Test("Several mirrors on one display all keep clear of the deadline", arguments: [true, false])
    func several(_ isTouched: Bool) {
        var looks = 0.0
        for phase in 0..<8 {
            let server = WindowServer(display: Self.display(phase: Double(phase) / 8), work: .usual, from: 100, seed: UInt64(phase))
            let mirrors = (0..<4).map { _ in
                let mirror = Mirror(server: server, knowsDisplay: true)
                if isTouched { mirror.touched = 0..<Int.max }
                return mirror
            }
            Mirror.play(mirrors.enumerated().map { number, mirror in
                (mirror, Stream(seconds: 63, seed: UInt64(10 * phase + number)) { 0.004 * Double(number) + max(-0.004, 0.000_59 * $0.normal()) })
            })
            let dropped = mirrors.map { $0.shown(from: Self.settled).dropped }
            // Of 3,600 frames each.
            #expect(dropped.reduce(0, +) <= (isTouched ? 24 : 4))
            looks += mirrors.reduce(0) { $0 + Double($1.looks) / Double($1.arrivals.count) } / 32
        }
        #expect(looks < 2)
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

    @Test("From a touch on, for as long as the answer to it may be moving, frames are not held for an even rhythm")
    func touched() {
        let mirror = Self.mirror(knowsDisplay: false)
        mirror.touched = 600..<601
        mirror.play(Stream(seconds: 20, seed: 9) { 0.012 * $0.unit() })
        func longestHold(_ frames: Range<Int>) -> TimeInterval {
            mirror.handedOver.filter { frames.contains($0.frame) }.map { $0.time - mirror.arrivals[$0.frame] }.max() ?? 0
        }
        #expect(longestHold(300..<600) > 0.010)
        // It is not shown before the one ahead of it, which came a little before the touch.
        #expect(longestHold(601..<660) < 0.000_01)
        #expect(longestHold(720..<1_200) > 0.010)
    }

    @Test("While someone drags, frames keep clear of the deadline, but are hardly later on the display than at once, however unevenly they come",
          arguments: [(0.000_1, 5.0, 1.0, 0.000_4), (0.000_59, 15, 1, 0.001_35), (0.001_5, 50, 14, 0.001_4), (0.003, 90, 45, 0.001_6)])
    func dragged(_ unevenness: Double, _ without: Double, _ with: Double, _ later: TimeInterval) {
        let compared = Self.compare(phases: 48, isTouched: true) {
            Stream(seconds: 23, seed: $0) { max(-0.004, unevenness * $0.normal()) }
        } mirror: { phase, seed, knowsDisplay in
            Self.mirror(phase: phase, rate: seed.isMultiple(of: 2) ? 59.992 : 60.008, seed: seed, knowsDisplay: knowsDisplay)
        }
        #expect(Self.mean(compared.missed(\.without)) > without)
        #expect(Self.mean(compared.missed(\.with)) < with)
        // Nor are many more lost than at once wherever in the refresh they come.
        #expect(zip(compared.missed(\.without), compared.missed(\.with)).allSatisfy { $1 < $0 + 15 })
        #expect(compared.added < later)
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
        guard let picture = presenter.takeDueFrame(at: .infinity) else { return }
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

    @Test("Frames are handed over from the presentation thread, each at its time", .timeLimit(.minutes(1)))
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
