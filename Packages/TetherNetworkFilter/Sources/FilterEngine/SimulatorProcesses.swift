import Darwin
import Foundation

enum SimulatorProcesses {
    static func process(_ pid: pid_t) -> ProcessIdentity? {
        var information = proc_bsdinfo()
        let count = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard pid > 1, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &information, count) == count,
              information.pbi_pid == pid, let parent = pid_t(exactly: information.pbi_ppid) else { return nil }
        let name = withUnsafeBytes(of: information.pbi_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        let birth = information.pbi_start_tvsec * 1_000_000 + information.pbi_start_tvusec
        return ProcessIdentity(pid: pid, parent: parent, user: information.pbi_uid, birth: birth, name: name)
    }

    static func resolve(device: UUID, user: uid_t) -> SimulatorRoot? {
        guard user != 0, let uid = Int32(exactly: user) else { return nil }
        var query = [CTL_KERN, KERN_PROC, KERN_PROC_UID, uid]
        var size = 0
        guard sysctl(&query, 4, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        let stride = MemoryLayout<kinfo_proc>.stride
        var processes = [kinfo_proc](repeating: kinfo_proc(), count: size / stride + 32)
        size = processes.count * stride
        guard sysctl(&query, 4, &processes, &size, nil, 0) == 0 else { return nil }
        var found: SimulatorRoot?
        for entry in processes.prefix(size / stride) {
            let name = withUnsafeBytes(of: entry.kp_proc.p_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
            guard name == "launchd_sim", let root = process(entry.kp_proc.p_pid), root.user == user, root.name == name,
                  identifies(device, in: arguments(of: root.pid)), isSimulatorExecutable(root.pid),
                  process(root.pid) == root else { continue }
            guard found == nil else { return nil }
            found = SimulatorRoot(device: device, process: root)
        }
        return found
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
