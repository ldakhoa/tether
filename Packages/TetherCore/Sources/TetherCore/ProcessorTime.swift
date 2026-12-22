import Darwin

/// The processor time this user's processes have used, and the share of a core it makes up.
public enum ProcessorTime {
    private static let nanosecondsPerTick: Double = {
        var timebase = mach_timebase_info_data_t()
        guard mach_timebase_info(&timebase) == KERN_SUCCESS, timebase.denom > 0 else { return 1 }
        return Double(timebase.numer) / Double(timebase.denom)
    }()

    /// The seconds each of `processes` has used so far, without those that ended or that belong
    /// to someone else.
    public static func seconds(of processes: [pid_t]) -> [pid_t: Double] {
        var used: [pid_t: Double] = [:]
        for pid in processes where pid > 0 {
            var usage = rusage_info_v2()
            let status = withUnsafeMutablePointer(to: &usage) {
                $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                    proc_pid_rusage(pid, RUSAGE_INFO_V2, $0)
                }
            }
            guard status == 0 else { continue }
            used[pid] = Double(usage.ri_user_time + usage.ri_system_time) * nanosecondsPerTick / 1e9
        }
        return used
    }

    /// What was used between two readings `elapsed` apart, in percent of one core: 100 is one
    /// core kept busy, and several busy cores are more. A process that ended in between is left
    /// out, and one that began counts whole.
    public static func percent(from first: [pid_t: Double], to last: [pid_t: Double], elapsed: Duration) -> Int? {
        let seconds = elapsed / .seconds(1)
        guard seconds > 0 else { return nil }
        let used = last.reduce(0) { $0 + max(0, $1.value - (first[$1.key] ?? 0)) }
        return Int((used / seconds * 100).rounded())
    }
}
