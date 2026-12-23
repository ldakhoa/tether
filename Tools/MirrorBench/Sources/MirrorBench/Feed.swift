import Darwin
import Foundation
import IOSurface
import Synchronization
import TetherCore

/// Plays a trace: delivers each frame, from a thread of its own, at the time it arrived.
final class Feed: Sendable {
    private let trace: Trace
    private let pictures: NumberedPictures
    let start: TimeInterval
    private let arrivals: Mutex<[TimeInterval]>
    private let saysWhenDrawn: Bool
    private let watch: @Sendable (IOSurface, Int) -> Void

    /// - Parameters:
    ///   - saysWhenDrawn: Whether the frames come with the time the device drew them.
    ///   - watch: Called with each picture and its number just before it is delivered.
    init(
        trace: Trace, pictures: NumberedPictures, start: TimeInterval, saysWhenDrawn: Bool, watch: @escaping @Sendable (IOSurface, Int) -> Void
    ) {
        self.trace = trace
        self.pictures = pictures
        self.start = start
        self.saysWhenDrawn = saysWhenDrawn
        self.watch = watch
        arrivals = Mutex(Array(repeating: .nan, count: trace.frames.count))
    }

    /// When each frame was delivered; no number for one that never was.
    var delivered: [TimeInterval] { arrivals.withLock { $0 } }

    func play(to deliver: @escaping @Sendable (DisplayFrame) -> Void) async {
        await withCheckedContinuation { done in
            let thread = Thread { [self] in
                becomeRealTime()
                for (number, frame) in trace.frames.enumerated() {
                    let ready = pictures.picture(number)
                    sleep(until: start + frame.arrival)
                    // Every picture is still in use when the display has stood still for long: a frame of
                    // that time is lost, as it is to a device whose video is not taken off its hands.
                    guard let picture = ready ?? pictures.picture(number) else { continue }
                    let now = HostClock.now
                    arrivals.withLock { $0[number] = now }
                    let source = saysWhenDrawn ? frame.source : nil
                    let frame = DisplayFrame(surface: picture, sequence: UInt64(number), sourceTime: source, arrivalTime: now)
                    watch(picture, number)
                    deliver(frame)
                }
                done.resume()
            }
            thread.qualityOfService = .userInteractive
            thread.start()
        }
    }
}

let ticksPerSecond: Double = {
    var timebase = mach_timebase_info_data_t()
    mach_timebase_info(&timebase)
    return 1_000_000_000 * Double(timebase.denom) / Double(timebase.numer)
}()

func sleep(until time: TimeInterval) {
    guard time > HostClock.now else { return }
    mach_wait_until(UInt64(time * ticksPerSecond))
}

/// Ordinary threads are woken milliseconds late, to save power.
func becomeRealTime() {
    var policy = thread_time_constraint_policy_data_t(
        period: UInt32(ticksPerSecond / 120), computation: UInt32(ticksPerSecond * 0.000_5),
        constraint: UInt32(ticksPerSecond * 0.002), preemptible: 1
    )
    let count = mach_msg_type_number_t(MemoryLayout<thread_time_constraint_policy_data_t>.size / MemoryLayout<integer_t>.size)
    withUnsafeMutablePointer(to: &policy) { pointer in
        pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { integers in
            _ = thread_policy_set(pthread_mach_thread_np(pthread_self()), thread_policy_flavor_t(THREAD_TIME_CONSTRAINT_POLICY), integers, count)
        }
    }
}
