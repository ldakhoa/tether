import Foundation

/// The part of each refresh in which the window server collects and draws what the next one shows.
///
/// A frame handed over at that time makes the next refresh or the one after it by chance. A device
/// and a display run at nearly the same rate, so once frames come at such a time they go on doing so
/// for many seconds, and all the while pictures are shown twice or not at all.
///
/// macOS does not say when that part is, and it depends on the Mac and on what else is on screen. So
/// it is learned from the frames themselves: some that met the window server at work move the nearest
/// edge past themselves, and one that came close to an edge without meeting it moves the edge back a
/// little. Meeting it at an edge costs nothing yet, as the pictures are collected further in.
struct CompositeZone: Equatable, Sendable {
    /// How far an edge moves for frames that met the window server. Frames wait at the end, so that
    /// one is always known well. They go before the start only once the two rates have drifted that
    /// far, and a picture is lost each time they have to come back: so that one moves further.
    private static let step = (start: 0.002, end: 0.001)
    /// How far from the frames that met the window server first the end is put.
    private static let firstEnd = 0.003
    /// How far an edge moves back for a frame close to it that did not.
    private static let retreat = 0.000_005
    private static let close = 0.000_3
    /// How far from an edge a frame may meet the window server and say something about that edge.
    private static let reach = 0.002
    /// In the zone nearly every frame meets the window server. One that does so alone met a hiccup:
    /// it takes this many of the last few frames to move an edge, or to put a zone where none was.
    private static let evidence = (edge: 2, zone: 3, of: 8)
    /// The share of a refresh the zone can have. However long the window server takes, there has to
    /// be some time for frames to come.
    private static let longest = 0.7

    /// Seconds after a refresh.
    private(set) var start: TimeInterval = 0
    /// Zero until something has been learned.
    private(set) var length: TimeInterval = 0
    /// When those of the last few frames that met the window server were handed over, and how many
    /// frames ago that was.
    private var met: [(phase: TimeInterval, age: Int)] = []

    static func == (a: Self, b: Self) -> Bool { a.start == b.start && a.length == b.length }

    /// How long a frame that would be handed over at `phase` has to wait to be clear, or nil if it is.
    ///
    /// - Parameter margin: How much before the zone counts as in it.
    func wait(at phase: TimeInterval, interval: TimeInterval, margin: TimeInterval) -> TimeInterval? {
        guard length > 0 else { return nil }
        let into = (phase - start + margin).wrapped(to: interval)
        return into < length + margin ? length + margin - into : nil
    }

    /// Takes in one frame: when after a refresh it was handed over, and whether it met the window
    /// server at work.
    mutating func learn(from phase: TimeInterval, metServer: Bool, interval: TimeInterval) {
        for index in met.indices { met[index].age += 1 }
        met.removeAll { $0.age >= Self.evidence.of }
        let into = (phase - start).wrapped(to: interval)
        let after = into - length
        let before = interval - into
        if metServer {
            met.append((phase, 0))
            if length > 0, after < Self.reach {
                if after > -Self.step.end, met.count >= Self.evidence.edge {
                    move(start: start, end: start + length + Self.step.end, keepsEnd: true, interval: interval)
                }
            } else if length > 0, before < Self.reach {
                if met.count >= Self.evidence.edge {
                    move(start: start - Self.step.start, end: start + length, keepsEnd: false, interval: interval)
                }
            } else if met.count >= Self.evidence.zone {
                startOver(interval: interval)
            }
        } else if length > 0 {
            if after >= 0, after < Self.close {
                move(start: start, end: start + length - Self.retreat, keepsEnd: true, interval: interval)
            } else if before < Self.close {
                move(start: start + Self.retreat, end: start + length, keepsEnd: true, interval: interval)
            }
        }
    }

    /// Puts the zone where the last few frames met the window server.
    private mutating func startOver(interval: TimeInterval) {
        guard let first = met.first?.phase else { return }
        let apart = met.map { ($0.phase - first + interval / 2).wrapped(to: interval) - interval / 2 }
        guard let earliest = apart.min(), let latest = apart.max(), latest - earliest < Self.reach else { return }
        move(start: first + earliest - Self.step.start, end: first + latest + Self.firstEnd, keepsEnd: true, interval: interval)
    }

    /// - Parameter keepsEnd: Which edge stays when the zone would get too long: the one that was
    ///   just learned.
    private mutating func move(start: TimeInterval, end: TimeInterval, keepsEnd: Bool, interval: TimeInterval) {
        length = min(max(end - start, 0), interval * Self.longest)
        self.start = (keepsEnd ? end - length : start).wrapped(to: interval)
    }
}

extension TimeInterval {
    /// This time in 0..<interval, a whole number of intervals away.
    func wrapped(to interval: TimeInterval) -> TimeInterval {
        let rest = truncatingRemainder(dividingBy: interval)
        return rest < 0 ? rest + interval : rest
    }
}
