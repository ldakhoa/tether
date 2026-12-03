import Foundation
import Network
import Synchronization

/// A Tether Mac found on the local network.
public struct DiscoveredMac: Identifiable, Hashable, Sendable {
    /// The Mac's stable identifier from its TXT record, or the service name when it has none.
    public let id: String
    public let name: String
    public let endpoint: NWEndpoint
    /// The protocol versions the Mac speaks, from its TXT record.
    public let minVersion: UInt16?
    public let maxVersion: UInt16?

    /// False when the Mac and this app share no protocol version: one of them needs an update.
    public var isCompatible: Bool {
        guard let minVersion, let maxVersion else { return true }
        let ours = remoteProtocolVersions()
        return minVersion <= ours.max && ours.min <= maxVersion
    }
}

/// Finds Tether Macs advertising remote control over Bonjour.
public final class RemoteBrowser: Sendable {
    public enum State: Sendable, Equatable {
        case idle
        case browsing
        /// Usually that local network access was declined; the message says what to do.
        case failed(String)
    }

    private let browser: NWBrowser
    private let queue = DispatchQueue(label: "dev.tether.remote.browser")
    private let macs = Fanout<[DiscoveredMac]>(initial: [])
    private let states = Fanout<State>(initial: .idle)

    public init() {
        let parameters = NWParameters()
        parameters.includePeerToPeer = false
        browser = NWBrowser(for: .bonjourWithTXTRecord(type: RemoteService.bonjourType, domain: nil), using: parameters)
    }

    deinit {
        browser.cancel()
    }

    /// The Macs found now, then every change.
    public func updates() -> AsyncStream<[DiscoveredMac]> { macs.stream() }
    public func stateUpdates() -> AsyncStream<State> { states.stream() }
    public var current: [DiscoveredMac] { macs.latest ?? [] }

    public func start() {
        guard browser.state == .setup else { return }
        let macs = self.macs
        let states = self.states
        browser.browseResultsChangedHandler = { results, _ in
            macs.send(results.compactMap(Self.mac).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending })
        }
        browser.stateUpdateHandler = { state in
            switch state {
            case .ready: states.send(.browsing)
            case .waiting(let error), .failed(let error):
                if case .dns(let code) = error, code == -65570 /* kDNSServiceErr_PolicyDenied */ {
                    states.send(.failed("Allow Tether to find devices on your local network in Settings › Privacy & Security › Local Network."))
                } else {
                    states.send(.failed(error.localizedDescription))
                }
            default: break
            }
        }
        browser.start(queue: queue)
    }

    public func stop() {
        browser.cancel()
    }

    static func mac(_ result: NWBrowser.Result) -> DiscoveredMac? {
        guard case .service(let name, _, _, _) = result.endpoint else { return nil }
        var id = name
        var minVersion: UInt16?
        var maxVersion: UInt16?
        if case .bonjour(let txt) = result.metadata {
            if let value = txt[RemoteService.hostIDKey], !value.isEmpty { id = value }
            if let versions = txt[RemoteService.versionsKey] {
                let parts = versions.split(separator: "-").compactMap { UInt16($0) }
                if parts.count == 2 { minVersion = parts[0]; maxVersion = parts[1] }
            }
        }
        return DiscoveredMac(id: id, name: name, endpoint: result.endpoint, minVersion: minVersion, maxVersion: maxVersion)
    }
}
