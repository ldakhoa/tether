import AppKit
import IOSurface
import Synchronization
import TetherCore

/// Finds out which pictures the display showed, and from when on, without capturing it.
///
/// When the picture on a layer is replaced, the window server lets go of the old one as soon as it has made
/// a picture of the screen without it, and the next refresh shows that. One that it has never drawn it lets
/// go of at once. So the surfaces tell what became of each frame. Nothing else in this tool uses them for
/// longer than it takes to hand a frame over.
final class DisplayWatch: Sendable {
    private struct State {
        /// The pictures that are in use.
        var used: [(mirror: Int, frame: Int, surface: IOSurface)] = []
        /// For each frame of each mirror, when its picture was not in use any more.
        var releases: [[TimeInterval]]
    }

    /// A picture that is free this soon after it was replaced was never drawn. The window server takes
    /// longer than this to make a picture of the screen.
    private static let atOnce = 0.000_5

    private let state: Mutex<State>
    private let isStopped = Atomic(false)

    init(frames: [Int]) {
        state = Mutex(State(releases: frames.map { Array(repeating: .nan, count: $0) }))
        let thread = Thread { [weak self] in
            becomeRealTime()
            while let self, !self.isStopped.load(ordering: .relaxed) {
                self.look()
                sleep(until: HostClock.now + 0.000_1)
            }
        }
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    /// Watches the picture of a frame. Someone has to hold the frame, so that it is in use already.
    func add(_ surface: IOSurface, frame: Int, mirror: Int) {
        state.withLock { $0.used.append((mirror, frame, surface)) }
    }

    private func look() {
        state.withLock { state in
            let now = HostClock.now
            state.used.removeAll { mirror, frame, surface in
                guard !surface.isInUse else { return false }
                state.releases[mirror][frame] = now
                return true
            }
        }
    }

    func stop() { isStopped.store(true, ordering: .relaxed) }

    /// The frames of a mirror that the display showed, and the refresh from which on it did.
    func shown(_ handOvers: [HandOvers.Entry], mirror: Int, refreshes: Refreshes) -> [(frame: Int, time: TimeInterval)] {
        let releases = state.withLock { $0.releases[mirror] }
        var result: [(frame: Int, time: TimeInterval)] = []
        /// When the window server had made the first picture without the frame that showed until then.
        var ready: TimeInterval?
        for (handOver, next) in zip(handOvers, handOvers.dropFirst()) {
            let released = releases[handOver.frame]
            guard released > next.end + Self.atOnce else { continue }
            if let ready { result.append((handOver.frame, refreshes.next(after: ready))) }
            ready = released
        }
        return result
    }
}

/// Asks a screen every second when it last refreshed. Its rate is known too well for that to matter in a
/// run of seconds, and not well enough for one of minutes.
@MainActor
final class RefreshLog {
    private(set) var all = Refreshes()
    private var looks: Task<Void, Never>?

    init(of screen: NSScreen) {
        all.look(at: screen)
        looks = Task { [weak self] in
            while (try? await Task.sleep(for: .seconds(1))) != nil { self?.all.look(at: screen) }
        }
    }

    func stop() { looks?.cancel() }
}

/// When the display refreshed during a run.
struct Refreshes {
    private var known: [(time: TimeInterval, interval: TimeInterval)] = []

    /// Asks the screen when it last did.
    @MainActor
    mutating func look(at screen: NSScreen) {
        known.append((screen.lastDisplayUpdateTimestamp, screen.minimumRefreshInterval))
    }

    /// The first one after `time`.
    func next(after time: TimeInterval) -> TimeInterval {
        guard let nearest = known.min(by: { abs($0.time - time) < abs($1.time - time) }) else { return time }
        return nearest.time + ((time - nearest.time) / nearest.interval).rounded(.up) * nearest.interval
    }
}
