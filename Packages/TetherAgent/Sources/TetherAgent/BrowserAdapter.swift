import Foundation
internal import TetherCoreFFI

/// What `start_browser_pairing` asked for, besides browser access on this Mac.
public struct AgentBrowserPairingRequest: Equatable, Sendable {
    /// Also serve the page over HTTPS on the local network, until Tether quits.
    public var network: Bool
    /// Extra host names a proxy on this Mac uses for the page, until Tether quits. Added to the
    /// names the person keeps in Settings ▸ Remote.
    public var allowHosts: [String]

    public init(network: Bool = false, allowHosts: [String] = []) {
        self.network = network
        self.allowHosts = allowHosts
    }
}

/// An open pairing code and the addresses a browser opens to use it.
public struct AgentBrowserPairing: Equatable, Sendable {
    /// The six digits.
    public var code: String
    public var expiresAt: Date
    public var attemptsLeft: Int
    /// `http://localhost:<port>/#pair=<code>`.
    public var localLink: URL
    /// The page's port on this Mac, for an SSH forward.
    public var port: UInt16
    /// The same link on each local network address, over HTTPS, while network access runs.
    public var networkLinks: [URL]
    /// The fingerprint of the certificate the network links are served with.
    public var certificateFingerprint: String?
    /// Why network access is not running when it was asked for.
    public var networkProblem: String?
    /// Every host name a proxy may use for the page: the person's and this run's.
    public var allowedHosts: [String]
    /// Whether remote control is on because of this run (this call, an earlier one or `tether
    /// headless --remote-browser`) rather than the person's setting, until Tether quits.
    public var turnedOnRemote: Bool

    public init(
        code: String,
        expiresAt: Date,
        attemptsLeft: Int,
        localLink: URL,
        port: UInt16,
        networkLinks: [URL] = [],
        certificateFingerprint: String? = nil,
        networkProblem: String? = nil,
        allowedHosts: [String] = [],
        turnedOnRemote: Bool
    ) {
        self.code = code
        self.expiresAt = expiresAt
        self.attemptsLeft = attemptsLeft
        self.localLink = localLink
        self.port = port
        self.networkLinks = networkLinks
        self.certificateFingerprint = certificateFingerprint
        self.networkProblem = networkProblem
        self.allowedHosts = allowedHosts
        self.turnedOnRemote = turnedOnRemote
    }
}

/// Remote control in a web browser, for `start_browser_pairing`. The core has already asked the
/// person. An implementation turns remote control and browser access on for this run when they
/// are off, without saving that in the person's settings, opens a pairing code and returns it.
/// Throw `AgentAppRefusal` (or any error) with a sentence when it cannot, for example when the
/// page's port is taken.
public protocol AgentBrowserControl: AnyObject, Sendable {
    @MainActor func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing
}

/// `AgentBrowserControl` as the core's browser host.
final class BrowserAdapter: FfiBrowserHost {
    private let control: any AgentBrowserControl

    init(_ control: any AgentBrowserControl) {
        self.control = control
    }

    func startBrowserPairing(request: FfiBrowserPairingRequest) async throws -> FfiBrowserPairing {
        do {
            let pairing = try await control.startBrowserPairing(
                AgentBrowserPairingRequest(network: request.network, allowHosts: request.allowHosts)
            )
            return FfiBrowserPairing(
                code: pairing.code,
                expiresAt: pairing.expiresAt,
                attemptsLeft: UInt32(clamping: max(pairing.attemptsLeft, 0)),
                localLink: pairing.localLink.absoluteString,
                port: pairing.port,
                networkLinks: pairing.networkLinks.map(\.absoluteString),
                certificateFingerprint: pairing.certificateFingerprint,
                networkProblem: pairing.networkProblem,
                allowedHosts: pairing.allowedHosts,
                turnedOnRemote: pairing.turnedOnRemote
            )
        } catch {
            throw FfiBrowserError.Refused(message: error.localizedDescription)
        }
    }
}
