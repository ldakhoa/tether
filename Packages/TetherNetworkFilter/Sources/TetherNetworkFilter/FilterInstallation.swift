import Foundation

public struct FilterInstallation: Sendable {
    public enum Decision: Equatable, Sendable {
        case install, enable, replace, decline
    }

    public static func decision(installed: [String], bundled: String) -> Decision {
        guard let version = build(bundled) else { return .decline }
        guard !installed.isEmpty else { return .install }
        guard installed.count == 1, let current = build(installed[0]), current <= version else { return .decline }
        return version == current ? .enable : .replace
    }

    private static func build(_ value: String) -> Int? {
        guard value.wholeMatch(of: /[1-9][0-9]{0,8}/) != nil else { return nil }
        return Int(value)
    }

    public static func inUse(_ name: String) -> Bool {
        ["launchd_sim", "emulator", "tether", "tether-hub", "tether-daemon"].contains(name) || name.hasPrefix("qemu-system-")
    }

    public static func localOperator(terminal: Bool, environment: [String: String]) -> Bool {
        terminal && ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"].allSatisfy { environment[$0] == nil }
    }

    public static func safeToInstall() -> Bool {
        var query = [CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0]
        var size = 0
        guard sysctl(&query, 4, nil, &size, nil, 0) == 0, size > 0 else { return false }
        let stride = MemoryLayout<kinfo_proc>.stride
        var processes = [kinfo_proc](repeating: kinfo_proc(), count: size / stride + 64)
        size = processes.count * stride
        guard sysctl(&query, 4, &processes, &size, nil, 0) == 0, size >= stride else { return false }
        return !processes.prefix(size / stride).contains { entry in
            let name = withUnsafeBytes(of: entry.kp_proc.p_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
            return inUse(name)
        }
    }
}
