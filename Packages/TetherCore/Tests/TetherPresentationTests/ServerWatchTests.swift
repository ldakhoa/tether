import Foundation
import IOSurface
import Testing

@testable import TetherPresentation

@Suite("Watch on the window server")
struct ServerWatchTests {
    /// Frames are handed over, and the window server has its hands on the marker of each.
    private static func handOver(_ watch: inout ServerWatch, at times: TimeInterval...) throws -> [IOSurface] {
        var markers: [IOSurface] = []
        for time in times {
            let next = watch.nextMarker(at: time)
            markers.append(try #require(next))
            next?.incrementUseCount()
        }
        return markers
    }

    @Test("A frame waits until the window server has let go of what the last one replaced, and hardly longer",
          arguments: [0.001_2, 0.004_7, 0.012, 0.016_9])
    func waits(_ freed: TimeInterval) throws {
        var watch = ServerWatch()
        let markers = try Self.handOver(&watch, at: 0, 1)
        #expect(markers[0] !== markers[1] && watch.marker === markers[1])
        defer { markers[1].decrementUseCount() }
        let start = 1.001
        var time = start
        var looks = 0
        while let next = watch.nextLook(at: time, waitingSince: start), looks < 1_000 {
            #expect(next > time)
            if time < 1 + freed, next >= 1 + freed { markers[0].decrementUseCount() }
            time = next
            looks += 1
        }
        #expect(time >= 1 + freed)
        #expect(time - 1 - freed < max(0.000_1, 0.25 * (time - start)) + 0.000_001)
        #expect(looks <= 25)
    }

    @Test("There is nothing to wait for before anything was replaced, nor when it is free at once as it was never drawn")
    func nothingToWaitFor() throws {
        var watch = ServerWatch()
        #expect(watch.marker == nil)
        let before = watch.nextLook(at: 0, waitingSince: 0)
        let first = try Self.handOver(&watch, at: 1)
        let afterFirst = watch.nextLook(at: 1.01, waitingSince: 1.01)
        first[0].decrementUseCount()
        let second = try Self.handOver(&watch, at: 2)
        let afterSecond = watch.nextLook(at: 2.01, waitingSince: 2.01)
        #expect(before == nil && afterFirst == nil && afterSecond == nil)
        second[0].decrementUseCount()
    }

    /// Frames 60 times a second for a while, each of which waits as long as it may. Which of them did.
    ///
    /// - Parameter isLate: Whether the window server lets go of what a frame replaced only after the one after it.
    private static func waiting(seconds: Double, isLate: (Int) -> Bool) throws -> [Bool] {
        var watch = ServerWatch()
        var held: [(frame: Int, marker: IOSurface)] = []
        defer { for item in held { item.marker.decrementUseCount() } }
        var waited: [Bool] = []
        for frame in 0..<Int(seconds * 60) {
            let time = Double(frame) / 60
            func letGo(of last: Int) {
                for item in held where item.frame <= last { item.marker.decrementUseCount() }
                held.removeAll { $0.frame <= last }
            }
            // What was replaced by the frame before this one, or by the one before that.
            letGo(of: frame - 3)
            let next = watch.nextLook(at: time, waitingSince: time)
            waited.append(next != nil)
            if next != nil {
                if !isLate(frame) { letGo(of: frame - 2) }
                _ = watch.nextLook(at: time + 0.01, waitingSince: time)
            }
            let marker = watch.nextMarker(at: time + 0.012)
            try #require(marker).incrementUseCount()
            held.append((frame, marker!))
        }
        return waited
    }

    @Test("Frames that wait in vain do not go on doing so, but for a try now and then")
    func inVain() throws {
        let waited = try Self.waiting(seconds: 20) { _ in true }
        let first = try #require(waited[2...].firstIndex(of: false))
        #expect((10...16).contains(first))
        // Five seconds of rest, and a try of a dozen frames.
        #expect(waited[first..<first + 295].allSatisfy { !$0 })
        #expect((40...60).contains(waited.count { $0 }))
        // It keeps up again.
        #expect(try Self.waiting(seconds: 20) { $0 < 100 }[320...].allSatisfy { $0 })
    }

    @Test("When a wait helps more often than not, they all go on waiting", arguments: [4, 5, 20])
    func rarelyInVain(_ every: Int) throws {
        #expect(try Self.waiting(seconds: 20) { $0.isMultiple(of: every) }[2...].allSatisfy { $0 })
    }

    @Test("One that has fallen behind is still waited for while it holds a few markers, and not any more once it holds them all")
    func fallenBehind() throws {
        var watch = ServerWatch()
        var shown: [IOSurface] = []
        for frame in 0..<5 {
            let time = Double(frame) / 60
            let marker = try Self.handOver(&watch, at: time)[0]
            #expect(!shown.contains { $0 === marker })
            shown.append(marker)
            let look = watch.nextLook(at: time + 0.01, waitingSince: time + 0.01)
            #expect((look == nil) == (frame == 0))
        }
        let sixth = watch.nextMarker(at: 0.085)
        let look = watch.nextLook(at: 0.09, waitingSince: 0.09)
        #expect(sixth == nil && look == nil && watch.marker === shown.last)
        // It has caught up, and shows the newest.
        for marker in shown.dropLast() { marker.decrementUseCount() }
        let next = watch.nextMarker(at: 0.1)
        let lookAgain = watch.nextLook(at: 0.105, waitingSince: 0.105)
        #expect(next != nil && next !== shown.last && lookAgain != nil)
        shown.last?.decrementUseCount()
        let lookAfter = watch.nextLook(at: 0.11, waitingSince: 0.105)
        #expect(lookAfter == nil)
    }
}
