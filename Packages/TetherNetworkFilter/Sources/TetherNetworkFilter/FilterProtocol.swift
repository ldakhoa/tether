import Foundation
import Security

public enum FilterIdentity {
    public static let manager = "dev.tether.Tether.Network"
    public static let provider = manager + ".Filter"
    public static let version = 1

    public static var team: String? {
        var running: SecCode?
        var code: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &running) == errSecSuccess, let running,
              SecCodeCopyStaticCode(running, [], &code) == errSecSuccess, let code,
              SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let team = (info as? [String: Any])?[kSecCodeInfoTeamIdentifier as String] as? String,
              team.wholeMatch(of: /[A-Z0-9]{10}/) != nil else { return nil }
        return team
    }

    public static func serviceName(team: String) -> String { "\(team).\(provider)" }

    public static func requirement(team: String, forProvider: Bool) -> String {
        let identities = forProvider ? [provider] : [manager, "dev.tether.Tether", "dev.tether.tether-daemon"]
        let names = identities.map { "identifier \"\($0)\"" }.joined(separator: " or ")
        return "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\" and (\(names))"
    }
}

public enum FilterOperation: Int, Sendable {
    case check = 1, read, takeOffline, bringOnline, renew
}

public enum FilterReport: Int, Sendable {
    case unavailable = 0, ready, online, offline, occupied, unidentified, incompatible
}

@objc public protocol TetherFilterProtocol {
    func request(_ version: Int, operation: Int, device: String, reply: @escaping (Int) -> Void)
}
