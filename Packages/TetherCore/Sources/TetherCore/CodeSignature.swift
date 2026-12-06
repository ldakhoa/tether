import Foundation
import Security

/// Whether the running build's code signature stays the same from one build to the next, which
/// decides whether it can keep secrets in the login Keychain without macOS asking for the
/// person's password.
///
/// The login Keychain lets an item be read without asking only by the apps its access list
/// names, and it names an app by its signature. A build signed with a team's certificate
/// (Developer ID for a release, or Apple Development) is named by its team and bundle
/// identifier, so every later build of it is trusted too. A build signed ad hoc, as a build from
/// source is, is named by the hash of its code, so each rebuild is a stranger to the items the
/// previous one saved, and reading them asks for the password every time. The data protection
/// keychain, which never asks, needs an application identifier entitlement that only a team's
/// provisioning profile grants, so an ad hoc build cannot use it either.
public enum CodeSigningKind: Sendable, Hashable {
    /// Signed with a team's certificate: the Keychain keeps trusting every build.
    case stable(teamIdentifier: String)
    /// Signed ad hoc, or with no team: every build has a signature of its own.
    case unstable

    /// The kind for a signature's team identifier and code directory flags
    /// (`kSecCodeInfoTeamIdentifier` and `kSecCodeInfoFlags`). Ad hoc wins over a team, and no
    /// team at all is unstable too.
    public init(teamIdentifier: String?, flags: UInt32) {
        let adHoc = flags & UInt32(SecCodeSignatureFlags.adhoc.rawValue) != 0
        if !adHoc, let teamIdentifier, !teamIdentifier.isEmpty {
            self = .stable(teamIdentifier: teamIdentifier)
        } else {
            self = .unstable
        }
    }

    public var isStable: Bool {
        if case .stable = self { true } else { false }
    }
}

/// Reads the running process's signature. Tests pass a fixed kind instead.
public protocol CodeSignatureReader: Sendable {
    func runningSigningKind() -> CodeSigningKind
}

/// The running process's signature, through the Security framework (no `codesign` process).
/// When the signature cannot be read the build counts as unstable, so it never reaches for the
/// Keychain and asks.
public struct SecurityCodeSignatureReader: CodeSignatureReader {
    public init() {}

    public func runningSigningKind() -> CodeSigningKind {
        var code: SecCode?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code else { return .unstable }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess, let staticCode else { return .unstable }
        var information: CFDictionary?
        let flags = SecCSFlags(rawValue: kSecCSSigningInformation)
        guard SecCodeCopySigningInformation(staticCode, flags, &information) == errSecSuccess,
              let information = information as? [String: Any]
        else { return .unstable }
        let team = information[kSecCodeInfoTeamIdentifier as String] as? String
        let codeFlags = (information[kSecCodeInfoFlags as String] as? NSNumber)?.uint32Value
        // Without the flags the signature cannot be told from an ad hoc one.
        guard let codeFlags else { return .unstable }
        return CodeSigningKind(teamIdentifier: team, flags: codeFlags)
    }
}

/// A reader that answers what it was given, for tests and previews.
public struct FixedCodeSignatureReader: CodeSignatureReader {
    public let kind: CodeSigningKind

    public init(_ kind: CodeSigningKind) {
        self.kind = kind
    }

    public func runningSigningKind() -> CodeSigningKind { kind }
}
