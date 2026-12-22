import Foundation
import Testing

@testable import TetherPresentation

@Suite("Start of the window server's work")
struct CompositeStartTests {
    private static let display = DisplayTiming(id: 7, refresh: 100, interval: 1 / 59.992)

    /// Lets the window server start `start` seconds after each of some refreshes.
    private static func add(
        to composite: inout CompositeStart, refreshes: Range<Int>, start: TimeInterval, spread: TimeInterval = 0.000_1
    ) {
        var random = Random(seed: UInt64(refreshes.lowerBound + 1))
        for refresh in refreshes {
            composite.add(display.refresh + Double(refresh) * display.interval + start + spread * random.normal(), on: display)
        }
    }

    /// How long after the zone's start a time of the refresh is, less than half a refresh before it when
    /// negative.
    private static func place(of phase: TimeInterval, in zone: CompositeStart.Zone) -> TimeInterval {
        (phase - zone.start + display.interval / 2).wrapped(to: display.interval) - display.interval / 2
    }

    @Test(
        "It is known after a few, wherever in the refresh it is and however much it varies",
        arguments: [0, 0.000_2, 0.001_9, 0.009, 0.016_6], [0, 0.000_1, 0.000_4])
    func found(_ start: TimeInterval, spread: TimeInterval) throws {
        var composite = CompositeStart()
        Self.add(to: &composite, refreshes: 0..<3, start: start, spread: spread)
        #expect(composite.zone == nil)
        Self.add(to: &composite, refreshes: 3..<24, start: start, spread: spread)
        let zone = try #require(composite.zone)
        // A frame has to be handed over half a millisecond before the start to make it for sure. The rest
        // is for how much starts vary, about three times that on either side, and for not seeing them exactly.
        let before = Self.place(of: start, in: zone) - 0.000_5, after = zone.length - Self.place(of: start, in: zone)
        #expect((max(0.000_1, 2 * spread)...0.000_2 + 4 * spread).contains(before))
        #expect((max(0.000_1, 2 * spread)...0.000_2 + 4 * spread).contains(after))
    }

    @Test("One that was held up says nothing about the others")
    func heldUp() throws {
        var composite = CompositeStart()
        Self.add(to: &composite, refreshes: 0..<24, start: 0.001_9)
        let known = try #require(composite.zone)
        for number in 0..<11 {
            Self.add(to: &composite, refreshes: 100 + number..<101 + number, start: 0.004 + 0.001_1 * Double(number))
        }
        let zone = try #require(composite.zone)
        #expect(abs(zone.start - known.start) < 0.000_3)
        #expect(zone.length <= known.length)
    }

    @Test("A window server that starts at any time has none to keep clear of")
    func noTime() {
        var random = Random(seed: 3)
        var composite = CompositeStart()
        for number in 0..<200 {
            composite.add(100 + (Double(number) + random.unit()) * Self.display.interval, on: Self.display)
            if number > 24 { #expect(composite.zone == nil) }
        }
    }

    @Test("Until it is known every frame is watched, and then a few in a second, around the time it is expected at")
    func watched() {
        var composite = CompositeStart()
        let start = 0.000_2
        for refresh in 0..<24 {
            let time = 100 + Double(refresh) * Self.display.interval + 0.005
            // At any time until the refresh after the next one.
            let watch = composite.watch(at: time, on: Self.display)
            #expect(watch.map { $0.lowerBound == time && $0.upperBound > time + 1.5 * Self.display.interval } == true)
            Self.add(to: &composite, refreshes: refresh + 1..<refresh + 2, start: start)
        }
        var watches: [ClosedRange<TimeInterval>] = []
        for refresh in 24..<144 {
            let time = 100 + Double(refresh) * Self.display.interval + 0.005
            guard let watch = composite.watch(at: time, on: Self.display) else { continue }
            watches.append(watch)
            let next = 100 + Double(refresh + 1) * Self.display.interval + start
            #expect((0.000_6...0.001_1).contains(next - watch.lowerBound))
            #expect((0.001_6...0.002_1).contains(watch.upperBound - next))
            // Now and then it leaves out a refresh, which does not mean that it starts at another time.
            if watches.count.isMultiple(of: 2) {
                composite.missed()
            } else {
                Self.add(to: &composite, refreshes: refresh + 1..<refresh + 2, start: start)
            }
        }
        #expect((7...9).contains(watches.count))
    }

    @Test("When it lies elsewhere all of a sudden, it is known again after a few frames")
    func moved() throws {
        var composite = CompositeStart()
        var refresh = 200
        Self.add(to: &composite, refreshes: 0..<refresh, start: 0.000_8)
        for start in [0.004_7, 0.000_8, 0.012] {
            var frames = 0
            let first = refresh
            while composite.expected.map({ !$0.contains(start) }) ?? true, refresh < first + 100 {
                refresh += 1
                let time = 100 + (Double(refresh) - 0.4) * Self.display.interval
                guard let watch = composite.watch(at: time, on: Self.display) else { continue }
                frames += 1
                if watch.contains(100 + Double(refresh) * Self.display.interval + start) {
                    Self.add(to: &composite, refreshes: refresh..<refresh + 1, start: start)
                } else {
                    composite.missed()
                }
            }
            #expect((2...15).contains(frames))
            #expect(try #require(composite.expected).contains(start))
            #expect(try #require(composite.zone).length < 0.001_5)
            refresh += 400
        }
    }

    @Test("A window server that leaves out refreshes all the time is not watched all the time")
    func rests() {
        var composite = CompositeStart()
        Self.add(to: &composite, refreshes: 0..<200, start: 0.000_8)
        var frames = 0
        // For a minute it makes a picture for one refresh in five.
        for refresh in 200..<3_800 {
            guard let watch = composite.watch(at: 100 + (Double(refresh) + 0.6) * Self.display.interval, on: Self.display) else { continue }
            frames += 1
            let next = (refresh + 1...refresh + 3).first { next in
                next.isMultiple(of: 5) && watch.contains(100 + Double(next) * Self.display.interval + 0.000_8)
            }
            if let next { Self.add(to: &composite, refreshes: next..<next + 1, start: 0.000_8) } else { composite.missed() }
        }
        #expect(frames < 900)
    }
}
