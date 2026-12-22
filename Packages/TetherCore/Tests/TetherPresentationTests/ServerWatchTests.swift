import Foundation
import IOSurface
import Testing

@testable import TetherPresentation

@Suite("Watch on the window server")
struct ServerWatchTests {
    /// A frame is handed over, and another one a second later.
    private static func handOver(_ watch: inout ServerWatch, watching watched: ClosedRange<TimeInterval>?) throws -> (first: IOSurface, second: IOSurface) {
        let first = watch.nextMarker(at: 0, watching: nil)
        first?.incrementUseCount()
        let second = watch.nextMarker(at: 1, watching: watched.map { 1 + $0.lowerBound...1 + $0.upperBound })
        second?.incrementUseCount()
        return (try #require(first), try #require(second))
    }

    /// Lets the window server let go of the first frame's marker `freed` seconds after the second one was
    /// handed over, and looks whenever the watch asks to.
    private static func findings(freed: TimeInterval, watching watched: ClosedRange<TimeInterval>?) throws -> (found: [ServerWatch.Finding], looks: Int) {
        var watch = ServerWatch()
        let (first, second) = try handOver(&watch, watching: watched)
        defer { second.decrementUseCount() }
        #expect(second !== first)
        #expect(!watch.hasTakenLast)
        var found: [ServerWatch.Finding] = []
        var looks = 0
        var isFree = false
        while let time = watch.nextLook, looks < 10_000 {
            looks += 1
            if time >= 1 + freed, !isFree {
                first.decrementUseCount()
                isFree = true
            }
            if let finding = watch.look(at: time) { found.append(finding) }
        }
        if !isFree { first.decrementUseCount() }
        _ = watch.look(at: 2)
        #expect(watch.hasTakenLast)
        return (found, looks)
    }

    @Test("The start is when a marker that was replaced comes free", arguments: [0.000_6, 0.004_72, 0.016_9, 0.033])
    func start(_ freed: TimeInterval) throws {
        let (found, _) = try Self.findings(freed: freed, watching: 0...0.034)
        guard case .start(let time) = try #require(found.first) else { return #expect(found == []) }
        #expect(abs(time - 1 - freed) <= 0.000_1)
        #expect(found.count == 1)
    }

    @Test("A marker that comes free at once was never drawn, and tells nothing", arguments: [0, 0.000_03, 0.000_15])
    func neverDrawn(_ freed: TimeInterval) throws {
        #expect(try Self.findings(freed: freed, watching: 0...0.034).found == [])
    }

    @Test("Without a start while it is watched for, there was none at that time", arguments: [0.004, 0.020])
    func missed(_ freed: TimeInterval) throws {
        let (found, looks) = try Self.findings(freed: freed, watching: 0.010...0.012)
        #expect(found == [.missed])
        #expect(looks < 30)
    }

    @Test("Nothing is looked at when nobody wants to know")
    func notWatched() throws {
        #expect(try Self.findings(freed: 0.004, watching: nil).looks == 0)
    }

    @Test("A start between two looks that were far apart is not known")
    func lateLook() throws {
        var watch = ServerWatch()
        let (first, second) = try Self.handOver(&watch, watching: 0...0.034)
        defer { second.decrementUseCount() }
        var found = [watch.look(at: 1.000_4), watch.look(at: 1.000_5)]
        first.decrementUseCount()
        // The thread was busy with something else.
        found.append(watch.look(at: 1.002))
        #expect(found == [nil, nil, nil])
        #expect(watch.hasTakenLast)
        #expect(watch.nextLook == nil)
    }
}
