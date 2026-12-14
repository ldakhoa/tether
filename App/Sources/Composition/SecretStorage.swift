import Foundation
import TetherCore
import TetherRemoteHost

/// Where a launch keeps the secrets it remembers: the Mac's remote control identity with the
/// iPhones and iPads paired to it, and the device passcodes Settings ▸ Automation saves.
///
/// Decided by the running app's code signature, not by its build configuration: the login
/// Keychain trusts every build signed with the same team's certificate, but a build signed ad
/// hoc (any build from source, Debug or Release) has a new signature each time it is built, and
/// reading the items an earlier build saved would ask for the login password after every
/// rebuild. See `CodeSigningKind`.
enum SecretStorage: Equatable, Sendable {
    /// The demo and the test host: memory only. They never read or write the Keychain or a file.
    case memory
    /// A build signed with a team's certificate, such as the release: the login Keychain.
    case keychain
    /// A build signed ad hoc. The remote control identity and pairings go in files only the
    /// person can read, in the build's own Application Support folder, so paired devices still
    /// connect after a relaunch. Device passcodes, which unlock the devices themselves, are kept
    /// in memory only and forgotten when the app quits, rather than written to disk.
    case adHocBuild

    /// The storage for a launch. The demo and the test host never touch real secrets; every
    /// other launch (with a window, hidden for an agent, or headless) follows the signature, so a
    /// build signed ad hoc never reads the Keychain and never asks for the password.
    static func choose(for options: LaunchOptions, signature: CodeSigningKind) -> SecretStorage {
        if options.usesDemo || options.isTestHost { return .memory }
        return signature.isStable ? .keychain : .adHocBuild
    }

    /// The store for Settings ▸ Automation's saved passcodes.
    func passcodeStore(identity: TetherIdentity = Tether.identity) -> any PasscodeStore {
        switch self {
        case .memory, .adHocBuild: InMemoryPasscodeStore()
        case .keychain: KeychainPasscodeStore(service: identity.passcodeKeychainService)
        }
    }

    func fleetStore(identity: TetherIdentity = Tether.identity) -> any RemoteSecureStore {
        switch self {
        case .keychain: KeychainSecureStore(service: identity.remoteKeychainService)
        case .memory, .adHocBuild: MemorySecureStore()
        }
    }

    /// The store for the Mac's remote control identity and the devices paired with it.
    func remoteStore(identity: TetherIdentity = Tether.identity, base: URL = .applicationSupportDirectory) -> any RemoteSecureStore {
        switch self {
        case .memory: MemorySecureStore()
        case .keychain: KeychainSecureStore(service: identity.remoteKeychainService)
        case .adHocBuild: FileSecureStore(directory: identity.remoteCredentialsDirectory(base: base))
        }
    }

    /// Saved passcodes last only until the app quits; Settings and the handoff banner say so.
    var keepsPasscodesUntilQuit: Bool { self == .adHocBuild }
}
