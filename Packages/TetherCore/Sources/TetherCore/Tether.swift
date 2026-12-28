import Foundation

/// Product-wide constants shared by the app, the MCP server and the command-line shim.
public enum Tether {
    public static let productName = "Tether"

    /// Stable uses the release identifier. Nightly and Debug append their own suffixes.
    public static let identity = TetherIdentity.running

    /// The running build's bundle identifier.
    public static var bundleIdentifier: String { identity.bundleIdentifier }

    /// Name agents register the MCP server under (`claude mcp add tether -- …`).
    public static let mcpServerName = identity.commandName

    /// File name of the stdio shim inside `Tether.app/Contents/MacOS`.
    public static let mcpExecutableName = "tether-mcp"

    /// Argument the stdio shim starts the app with, so the app stays out of the way.
    public static let launchedByAgentArgument = "--launched-by-agent"

    /// Environment variable that overrides `mcpSocketURL`. Tests use it to point at a private socket.
    public static let mcpSocketEnvironmentKey = "TETHER_MCP_SOCKET"

    /// The running build's folder in `~/Library/Application Support`.
    public static var applicationSupportDirectory: URL { identity.applicationSupportDirectory() }

    /// Unix domain socket the app's MCP server listens on and the stdio shim connects to.
    public static var mcpSocketURL: URL {
        if let override = ProcessInfo.processInfo.environment[mcpSocketEnvironmentKey], !override.isEmpty {
            return URL(filePath: override)
        }
        return identity.mcpSocketURL()
    }
}

/// Which build of Tether this is, and the names and folders that follow from its bundle
/// identifier, so a Debug build never shares anything with the release app beside it.
///
/// The release values (`dev.tether.Tether`, `~/Library/Application Support/Tether`, …) are fixed:
/// tests pin them through `TetherIdentity.release`.
public struct TetherIdentity: Sendable, Hashable {
    /// The release app's bundle identifier.
    public static let releaseBundleIdentifier = "dev.tether.Tether"

    public static let release = TetherIdentity(bundleIdentifier: releaseBundleIdentifier)

    public static let nightly = TetherIdentity(bundleIdentifier: releaseBundleIdentifier + ".nightly")
    public static let debug = TetherIdentity(bundleIdentifier: releaseBundleIdentifier + ".debug")

    public let bundleIdentifier: String

    public init(bundleIdentifier: String) {
        self.bundleIdentifier = bundleIdentifier
    }

    /// The identity for a bundle identifier: one of Tether's own (`dev.tether.Tether` or
    /// `dev.tether.Tether.<variant>`), else the release's. Command-line tools and package tests
    /// run in bundles that are not Tether's and keep the release values.
    public static func resolving(_ bundleIdentifier: String?) -> TetherIdentity {
        guard let bundleIdentifier,
              bundleIdentifier == releaseBundleIdentifier
              || (bundleIdentifier.hasPrefix(releaseBundleIdentifier + ".") && bundleIdentifier.count > releaseBundleIdentifier.count + 1)
        else { return .release }
        return TetherIdentity(bundleIdentifier: bundleIdentifier)
    }

    /// The running process's.
    public static var running: TetherIdentity { resolving(Bundle.main.bundleIdentifier) }

    /// What follows the release identifier (`debug`), or nil for the release.
    public var variant: String? {
        guard bundleIdentifier != Self.releaseBundleIdentifier else { return nil }
        let prefix = Self.releaseBundleIdentifier + "."
        return bundleIdentifier.hasPrefix(prefix) ? String(bundleIdentifier.dropFirst(prefix.count)) : bundleIdentifier
    }

    public var isNightly: Bool { self == .nightly }

    /// The command on PATH and the server name in agent configurations.
    public var commandName: String { isNightly ? "tether-nightly" : "tether" }

    public var isRelease: Bool { variant == nil }

    /// The name people see, and the name of the folders that are
    /// named after the product rather than the bundle.
    public var displayName: String {
        guard let variant else { return Tether.productName }
        return Tether.productName + " " + variant.prefix(1).uppercased() + variant.dropFirst()
    }

    /// `~/Library/Application Support/Tether` (the release) or `…/Tether Debug`: the socket and
    /// the record of temporary simulators.
    public func applicationSupportDirectory(base: URL = .applicationSupportDirectory) -> URL {
        base.appending(path: displayName, directoryHint: .isDirectory)
    }

    /// `~/Library/Application Support/Tether/mcp.sock` for the release.
    public func mcpSocketURL(base: URL = .applicationSupportDirectory) -> URL {
        applicationSupportDirectory(base: base).appending(path: "mcp.sock")
    }

    /// `~/Library/Application Support/dev.tether.Tether` for the release: the driver project,
    /// network captures, network routing libraries and the build history.
    public func bundleSupportDirectory(base: URL = .applicationSupportDirectory) -> URL {
        base.appending(path: bundleIdentifier, directoryHint: .isDirectory)
    }

    /// `~/Library/Application Support/dev.tether.Tether/Reviews` for the release.
    public func reviewsDirectory(base: URL = .applicationSupportDirectory) -> URL {
        bundleSupportDirectory(base: base).appending(path: "Reviews", directoryHint: .isDirectory)
    }

    /// `~/Library/Caches/dev.tether.Tether` for the release: builds and the files kept for agents.
    public func cachesDirectory(base: URL = .cachesDirectory) -> URL {
        base.appending(path: bundleIdentifier, directoryHint: .isDirectory)
    }

    /// `~/Library/Logs/Tether/Headless.log` for the release, relative to the home folder.
    public var headlessLogPath: String { "Library/Logs/\(displayName)/Headless.log" }

    /// The Logger subsystem.
    public var loggerSubsystem: String { bundleIdentifier }

    /// The distributed notification `tether app quit` posts and the app quits on.
    public var quitRequestName: String { bundleIdentifier + ".quitRequest" }

    /// The Keychain service saved device passcodes are kept under.
    public var passcodeKeychainService: String { bundleIdentifier + ".device-passcodes" }

    /// The Keychain service the Mac's remote control identity and pairings are kept under.
    public var remoteKeychainService: String { bundleIdentifier + ".remote" }

    /// `~/Library/Application Support/Tether Debug/Remote Control` for a Debug build: where a
    /// build signed ad hoc keeps the Mac's remote control identity and pairings, readable only by
    /// the person, instead of the Keychain (see `CodeSigningKind`).
    public func remoteCredentialsDirectory(base: URL = .applicationSupportDirectory) -> URL {
        applicationSupportDirectory(base: base).appending(path: "Remote Control", directoryHint: .isDirectory)
    }

    /// The loopback port the remote control web page is served on: 48631 for the release and
    /// 48632 for Debug, 48651 for Nightly. A browser keeps its key and pairings per origin, and the port is
    /// part of the origin, so each build is paired separately and the builds can run side by side.
    public var remoteBrowserPort: UInt16 {
        if isRelease { return 48631 }
        if isNightly { return 48651 }
        return 48632
    }

    /// The port the same page is served on over HTTPS to other machines on the local network,
    /// when the person allows it: 48633 for the release and 48634 for Debug, 48652 for Nightly.
    public var remoteBrowserSecurePort: UInt16 {
        if isRelease { return 48633 }
        if isNightly { return 48652 }
        return 48634
    }

    /// The port the listener iPhones and iPads connect to is on: 48637 for the release and 48638
    /// for Debug and 48653 for Nightly. Bonjour finds it on any port, but a device that reaches the Mac by
    /// address (over Tailscale, or an address typed in) keeps the port, so it stays the same.
    public var remoteCompanionPort: UInt16 {
        if isRelease { return 48637 }
        if isNightly { return 48653 }
        return 48638
    }

    /// Every port of this Mac that this build listens on when its features are on.
    public var remotePorts: [UInt16] { [remoteBrowserPort, remoteBrowserSecurePort, remoteCompanionPort] }
}
