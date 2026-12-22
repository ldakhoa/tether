import Darwin
import Foundation

/// Decides when a guest that just started has become quiet: its processes used less than
/// `threshold` of one processor core for `quietFor`, or `limit` passed first. A first start does
/// work that every later one would repeat (indexing, app optimization), so a device that is saved
/// or offered ahead is better once that is over.
struct GuestSettle: Sendable {
    static let threshold = 0.3
    static let quietFor: Duration = .seconds(20)
    static let limit: Duration = .seconds(300)
    static let interval: Duration = .seconds(2)

    struct Outcome: Equatable, Sendable {
        var seconds: Int
        var quiet: Bool
    }

    private var last: (at: Duration, used: [pid_t: UInt64])?
    private var quietSince: Duration?

    /// Takes a reading: the processor time in nanoseconds each of the guest's processes has used,
    /// `at` this long after the wait began. Returns the outcome once there is one.
    mutating func add(_ used: [pid_t: UInt64], at: Duration) -> Outcome? {
        defer { last = (at, used) }
        if let last, at > last.at {
            var work: UInt64 = 0
            for (pid, now) in used {
                let before = last.used[pid] ?? 0
                // A smaller number is another process that took over the ID.
                work += now >= before ? now - before : now
            }
            // No process to read says nothing about the guest, least of all that it is quiet.
            if !used.isEmpty, !last.used.isEmpty, Double(work) / Double(Self.nanoseconds(at - last.at)) < Self.threshold {
                let since = quietSince ?? last.at
                quietSince = since
                if at - since >= Self.quietFor { return Outcome(seconds: Self.seconds(at), quiet: true) }
            } else {
                quietSince = nil
            }
        }
        return at >= Self.limit ? Outcome(seconds: Self.seconds(at), quiet: false) : nil
    }

    static func seconds(_ duration: Duration) -> Int { Int(duration.components.seconds) }

    private static func nanoseconds(_ duration: Duration) -> Int64 {
        duration.components.seconds * 1_000_000_000 + duration.components.attoseconds / 1_000_000_000
    }

    /// Reads `processes` until the guest is quiet, for at most five minutes.
    static func wait(processes: @escaping @Sendable () async -> [pid_t]) async throws -> Outcome {
        let clock = ContinuousClock()
        let began = clock.now
        var settle = GuestSettle()
        while true {
            try Task.checkCancellation()
            let pids = await processes()
            if let outcome = settle.add(processorTime(of: pids), at: began.duration(to: clock.now)) { return outcome }
            try await Task.sleep(for: interval)
        }
    }

    static func processorTime(of pids: [pid_t]) -> [pid_t: UInt64] {
        var base = mach_timebase_info_data_t()
        guard mach_timebase_info(&base) == KERN_SUCCESS, base.denom > 0 else { return [:] }
        var used: [pid_t: UInt64] = [:]
        for pid in pids {
            var info = rusage_info_v0()
            let read = withUnsafeMutablePointer(to: &info) { pointer in
                pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                    proc_pid_rusage(pid, RUSAGE_INFO_V0, $0)
                }
            }
            guard read == 0 else { continue }
            used[pid] = (info.ri_user_time + info.ri_system_time) * UInt64(base.numer) / UInt64(base.denom)
        }
        return used
    }
}
