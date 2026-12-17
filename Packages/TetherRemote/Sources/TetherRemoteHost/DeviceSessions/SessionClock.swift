import Foundation
import Synchronization

/// The time device sessions run on. Tests replace it with `ManualSessionClock`, so no test waits
/// on real time.
public protocol SessionClock: Sendable {
    var now: Date { get }
    /// Returns at `deadline` or later; throws when the task is cancelled first.
    func sleep(until deadline: Date) async throws
}

/// The wall clock. Deadlines are wall-clock times, so a Mac that slept past one sees it as passed
/// when it wakes.
public struct SystemSessionClock: SessionClock {
    public init() {}

    public var now: Date { Date() }

    public func sleep(until deadline: Date) async throws {
        // Wakes at least once a minute: a sleeping Mac can delay a long timer past its deadline.
        while Date() < deadline {
            try await Task.sleep(for: .seconds(min(60, max(0.05, deadline.timeIntervalSinceNow))))
        }
    }
}

/// A clock that moves only when told to, for tests.
public final class ManualSessionClock: SessionClock {
    private struct Sleeper {
        let deadline: Date
        let continuation: CheckedContinuation<Void, any Error>
    }

    private struct State {
        var now: Date
        var sleepers: [UUID: Sleeper] = [:]
    }

    private let state: Mutex<State>

    public init(now: Date = Date(timeIntervalSince1970: 1_800_000_000)) {
        state = Mutex(State(now: now))
    }

    public var now: Date { state.withLock { $0.now } }

    /// How many tasks wait on the clock.
    public var sleeperCount: Int { state.withLock { $0.sleepers.count } }

    public func advance(by interval: TimeInterval) {
        let due = state.withLock { state in
            state.now = state.now.addingTimeInterval(interval)
            let now = state.now
            let due = state.sleepers.filter { $0.value.deadline <= now }
            for id in due.keys { state.sleepers[id] = nil }
            return due.values.map(\.continuation)
        }
        for continuation in due { continuation.resume() }
    }

    public func sleep(until deadline: Date) async throws {
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let resumeNow = state.withLock { state -> Bool in
                    // Checked under the lock the cancellation handler takes, so a cancellation
                    // either sees this sleeper or is seen here.
                    if state.now >= deadline || Task.isCancelled { return true }
                    state.sleepers[id] = Sleeper(deadline: deadline, continuation: continuation)
                    return false
                }
                if resumeNow {
                    if Task.isCancelled { continuation.resume(throwing: CancellationError()) } else { continuation.resume() }
                }
            }
        } onCancel: {
            let sleeper = state.withLock { $0.sleepers.removeValue(forKey: id) }
            sleeper?.continuation.resume(throwing: CancellationError())
        }
    }
}
