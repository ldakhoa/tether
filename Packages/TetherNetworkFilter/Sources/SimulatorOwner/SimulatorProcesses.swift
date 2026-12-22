import Darwin
import Foundation

/// One process of this Mac. The time it started tells it from a later one with the same number.
public struct ProcessIdentity: Equatable, Sendable {
    public let pid: pid_t
    public let parent: pid_t
    public let user: uid_t
    public let birth: UInt64
    public let name: String

    public init(pid: pid_t, parent: pid_t, user: uid_t, birth: UInt64, name: String) {
        self.pid = pid
        self.parent = parent
        self.user = user
        self.birth = birth
        self.name = name
    }
}

/// The `launchd_sim` of one booted simulator, which every process of that simulator descends from.
public struct SimulatorRoot: Equatable, Sendable {
    public let device: UUID
    public let process: ProcessIdentity

    public init(device: UUID, process: ProcessIdentity) {
        self.device = device
        self.process = process
    }
}

/// Tells which simulator a process of this Mac belongs to.
public enum SimulatorProcesses {
    public static func process(_ pid: pid_t) -> ProcessIdentity? {
        var information = proc_bsdinfo()
        let count = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard pid > 1, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &information, count) == count,
              information.pbi_pid == pid, let parent = pid_t(exactly: information.pbi_ppid) else { return nil }
        let name = withUnsafeBytes(of: information.pbi_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        let birth = information.pbi_start_tvsec * 1_000_000 + information.pbi_start_tvusec
        return ProcessIdentity(pid: pid, parent: parent, user: information.pbi_uid, birth: birth, name: name)
    }

    /// The running simulator with this identifier, or nil when there is none or more than one.
    public static func resolve(device: UUID, user: uid_t) -> SimulatorRoot? {
        var found: SimulatorRoot?
        for entry in table(of: user) where entry.name == "launchd_sim" {
            guard let root = process(entry.pid), root.user == user, root.name == entry.name,
                  identifies(device, in: arguments(of: root.pid)), isSimulatorExecutable(root.pid),
                  process(root.pid) == root else { continue }
            guard found == nil else { return nil }
            found = SimulatorRoot(device: device, process: root)
        }
        return found
    }

    /// The `launchd_sim` that `pid` descends from, or is. Nil for any other process, for one of
    /// another user, and when a number on the way up was given to a newer process.
    public static func root(
        above pid: pid_t, user: uid_t, process: (pid_t) -> ProcessIdentity? = Self.process
    ) -> ProcessIdentity? {
        var current = pid
        var childBirth = UInt64.max
        for _ in 0..<64 {
            guard current > 1, let entry = process(current), entry.pid == current, entry.user == user,
                  entry.birth > 0, entry.birth <= childBirth else { return nil }
            if entry.name == "launchd_sim" { return entry }
            guard entry.parent != current else { return nil }
            childBirth = entry.birth
            current = entry.parent
        }
        return nil
    }

    /// The numbers and names of a user's processes.
    static func table(of user: uid_t) -> [(pid: pid_t, name: String)] {
        guard user != 0, let uid = Int32(exactly: user) else { return [] }
        var query = [CTL_KERN, KERN_PROC, KERN_PROC_UID, uid]
        var size = 0
        guard sysctl(&query, 4, nil, &size, nil, 0) == 0, size > 0 else { return [] }
        let stride = MemoryLayout<kinfo_proc>.stride
        var processes = [kinfo_proc](repeating: kinfo_proc(), count: size / stride + 32)
        size = processes.count * stride
        guard sysctl(&query, 4, &processes, &size, nil, 0) == 0 else { return [] }
        return processes.prefix(size / stride).map { entry in
            let name = withUnsafeBytes(of: entry.kp_proc.p_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
            return (entry.kp_proc.p_pid, name)
        }
    }

    static func identifies(_ device: UUID, in arguments: [String]) -> Bool {
        guard let executable = arguments.first, executable.hasSuffix("/launchd_sim") else { return false }
        let matches = arguments.dropFirst().compactMap { argument -> UUID? in
            guard argument.hasPrefix("/"), !argument.contains("/../") else { return nil }
            let path = argument.split(separator: "/")
            guard path.count >= 6, path[path.count - 6] == "Devices",
                  path.suffix(4).elementsEqual(["data", "var", "run", "launchd_bootstrap.plist"]) else { return nil }
            return UUID(uuidString: String(path[path.count - 5]))
        }
        return matches == [device]
    }

    private static func isSimulatorExecutable(_ pid: pid_t) -> Bool {
        var path = [UInt8](repeating: 0, count: 4096)
        let count = proc_pidpath(pid, &path, UInt32(path.count))
        guard count > 0 else { return false }
        return String(decoding: path.prefix { $0 != 0 }, as: UTF8.self).hasSuffix("/launchd_sim")
    }

    private static func arguments(of pid: pid_t) -> [String] {
        var query = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&query, 3, nil, &size, nil, 0) == 0, size > 4, size <= 4_194_304 else { return [] }
        var buffer = [UInt8](repeating: 0, count: size)
        guard sysctl(&query, 3, &buffer, &size, nil, 0) == 0, size > 4 else { return [] }
        return parseArguments(buffer.prefix(size))
    }

    static func parseArguments(_ bytes: ArraySlice<UInt8>) -> [String] {
        guard bytes.count > 4 else { return [] }
        let count = bytes.withUnsafeBytes { Int($0.loadUnaligned(as: Int32.self)) }
        guard (1...1024).contains(count) else { return [] }
        var remaining = bytes.dropFirst(4)
        guard let end = remaining.firstIndex(of: 0), end > remaining.startIndex else { return [] }
        var values = [String(decoding: remaining[..<end], as: UTF8.self)]
        remaining = remaining[end...].drop(while: { $0 == 0 })
        for _ in 0..<count {
            guard let end = remaining.firstIndex(of: 0) else { return [] }
            values.append(String(decoding: remaining[..<end], as: UTF8.self))
            remaining = remaining[remaining.index(after: end)...]
        }
        return values
    }
}
