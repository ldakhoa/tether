import Darwin
import Foundation
import SystemConfiguration

/// Who and what the scrubber removes: the person's home folder, names and this Mac's names.
public struct HostIdentity: Sendable, Hashable {
    public var homePath: String
    public var userName: String
    public var fullName: String
    /// The name in System Settings › General › About.
    public var computerName: String?
    /// The Bonjour name (`…-MacBook-Pro`).
    public var localHostName: String?
    public var hostName: String?

    public init(
        homePath: String, userName: String, fullName: String = "",
        computerName: String? = nil, localHostName: String? = nil, hostName: String? = nil
    ) {
        self.homePath = homePath
        self.userName = userName
        self.fullName = fullName
        self.computerName = computerName
        self.localHostName = localHostName
        self.hostName = hostName
    }

    /// This Mac and the person using it.
    public static func current() -> HostIdentity {
        var buffer = [CChar](repeating: 0, count: 256)
        let hostName = gethostname(&buffer, buffer.count) == 0
            ? String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self) : nil
        return HostIdentity(
            homePath: NSHomeDirectory(),
            userName: NSUserName(),
            fullName: NSFullUserName(),
            computerName: SCDynamicStoreCopyComputerName(nil, nil) as String?,
            localHostName: SCDynamicStoreCopyLocalHostName(nil) as String?,
            hostName: hostName)
    }

    /// Every spelling of this Mac's names: the computer name, its hyphenated form, the local host
    /// name and the host name, each with and without `.local`.
    var machineNames: [String] {
        var names: [String] = []
        for name in [computerName, localHostName, hostName] {
            guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { continue }
            names.append(name)
            if name.lowercased().hasSuffix(".local") { names.append(String(name.dropLast(6))) }
        }
        if let computerName, !computerName.isEmpty {
            let hyphenated = computerName
                .replacingOccurrences(of: "’", with: "")
                .replacingOccurrences(of: "'", with: "")
                .replacingOccurrences(of: " ", with: "-")
            names.append(hyphenated)
        }
        return names
    }
}
