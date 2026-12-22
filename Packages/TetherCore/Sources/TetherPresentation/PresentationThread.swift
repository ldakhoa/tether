import Darwin
import QuartzCore
import Synchronization
import TetherCore

/// The thread that hands frames to Core Animation, one for all mirrors.
///
/// It is a real-time thread because the time of a hand-over is the whole point: the system wakes
/// other threads several milliseconds late to save power, and the main thread may be busy with a
/// layout. It sleeps whenever no frame is waiting.
final class PresentationThread: Sendable {
    static let shared = PresentationThread()

    private let presenters = Mutex<[ObjectIdentifier: Weak]>([:])
    private let wakeUp: semaphore_t

    private struct Weak {
        weak var presenter: FramePresenter?
    }

    private init() {
        var semaphore = semaphore_t()
        semaphore_create(mach_task_self_, &semaphore, SYNC_POLICY_FIFO, 0)
        wakeUp = semaphore
        let thread = Thread { [self] in run() }
        thread.name = "dev.tether.presentation"
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    func add(_ presenter: FramePresenter) {
        presenters.withLock { $0[ObjectIdentifier(presenter)] = Weak(presenter: presenter) }
    }

    func remove(_ presenter: ObjectIdentifier) {
        presenters.withLock { _ = $0.removeValue(forKey: presenter) }
    }

    /// Makes the thread look at its presenters again: a frame arrived that is due before anything
    /// it was waiting for.
    func wake() {
        semaphore_signal(wakeUp)
    }

    private func run() {
        Self.becomeRealTime()
        /// What the frames have told about the window server's start for each display.
        var starts: [DisplayTiming.Mode: CompositeStart] = [:]
        while true { sleep(until: handOver(starts: &starts)) }
    }

    /// Hands over every frame that is due, all in one commit, and returns when to look again.
    private func handOver(starts: inout [DisplayTiming.Mode: CompositeStart]) -> TimeInterval {
        // Only for as long as this takes: a mirror may close while the thread sleeps.
        let presenters = self.presenters.withLock { $0.values.compactMap(\.presenter) }
        let start = HostClock.now
        let due = presenters.compactMap { presenter in
            presenter.takeDueFrame(at: start, starts: &starts).map { (presenter, $0) }
        }
        if !due.isEmpty {
            // The pool this thread would otherwise never drain.
            autoreleasepool {
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                for (presenter, picture) in due { presenter.show(picture, at: start, starts: &starts) }
                CATransaction.commit()
                CATransaction.flush()
            }
            let end = HostClock.now
            for (presenter, picture) in due { presenter.didShow(picture, from: start, to: end) }
        }
        return presenters.compactMap(\.nextTime).min() ?? .infinity
    }

    private func sleep(until time: TimeInterval) {
        guard time.isFinite else {
            semaphore_wait(wakeUp)
            return
        }
        let left = time - HostClock.now
        guard left > 0 else { return }
        let nanoseconds = UInt64(min(left, 1) * 1_000_000_000)
        _ = semaphore_timedwait(
            wakeUp,
            mach_timespec_t(tv_sec: UInt32(nanoseconds / 1_000_000_000), tv_nsec: clock_res_t(nanoseconds % 1_000_000_000))
        )
    }

    private static func becomeRealTime() {
        var timebase = mach_timebase_info_data_t()
        mach_timebase_info(&timebase)
        func ticks(_ seconds: TimeInterval) -> UInt32 {
            UInt32(seconds * 1_000_000_000 * Double(timebase.denom) / Double(timebase.numer))
        }
        // A hand-over takes about a tenth of a millisecond, and has to have happened within two.
        var policy = thread_time_constraint_policy_data_t(
            period: ticks(1.0 / 120), computation: ticks(0.000_5), constraint: ticks(0.002), preemptible: 1
        )
        let count = mach_msg_type_number_t(
            MemoryLayout<thread_time_constraint_policy_data_t>.size / MemoryLayout<integer_t>.size
        )
        withUnsafeMutablePointer(to: &policy) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { integers in
                _ = thread_policy_set(
                    pthread_mach_thread_np(pthread_self()), thread_policy_flavor_t(THREAD_TIME_CONSTRAINT_POLICY), integers, count
                )
            }
        }
    }
}
