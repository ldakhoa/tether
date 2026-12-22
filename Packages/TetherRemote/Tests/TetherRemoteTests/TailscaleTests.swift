import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import TetherRemoteFFI
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

extension TailnetNameResolver {
    /// A resolver for a Mac whose interfaces have `192.0.2.4` and `addresses`, whose reverse lookup
    /// answers `name`, and that has no `tailscale` tool.
    static func fake(addresses: [String], name: String? = nil) -> TailnetNameResolver {
        TailnetNameResolver(sources: .init(
            interfaceAddresses: { ["192.0.2.4"] + addresses },
            reverseLookup: { _ in name },
            status: { nil }
        ))
    }
}

/// The made-up tailnet these tests use.
enum TestTailnet {
    static let name = "test-mac.example-tailnet.ts.net"
    static let v4 = "100.64.0.5"
    static let v6 = "[fd7a:115c:a1e0::5]"
    static let names = TailnetNames(addresses: [v4, v6], magicDNSName: name)

    /// `tailscale status --json` as a running Tailscale prints it, cut down to what is read.
    static func status(backendState: String? = "Running", dnsName: String? = name + ".") -> Data {
        var node: [String: Any] = ["HostName": "Test Mac", "TailscaleIPs": [v4, "fd7a:115c:a1e0::5"]]
        if let dnsName { node["DNSName"] = dnsName }
        var status: [String: Any] = ["Self": node, "Peer": [String: Any](), "MagicDNSSuffix": "example-tailnet.ts.net"]
        if let backendState { status["BackendState"] = backendState }
        return try! JSONSerialization.data(withJSONObject: status)
    }
}

@Suite struct TailnetNamesTests {
    @Test func theNameComesFromTailscalesStatus() {
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status()) == TestTailnet.name)
        // Older versions print no state; the name still counts.
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(backendState: nil)) == TestTailnet.name)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(dnsName: "Test-Mac.Example-Tailnet.TS.net.")) == TestTailnet.name)
        // Not running, no name, not a name, or not the status at all.
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(backendState: "Stopped")) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(backendState: "NeedsLogin")) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(dnsName: nil)) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(dnsName: "")) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(dnsName: "100.64.0.5")) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: TestTailnet.status(dnsName: "not a name.")) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: Data("{}".utf8)) == nil)
        #expect(TailnetNames.magicDNSName(fromStatus: Data("tailscale: not running".utf8)) == nil)
    }

    @Test func aReverseLookupCountsOnlyUnderTSNet() {
        #expect(TailnetNames.magicDNSName(fromReverseLookup: TestTailnet.name + ".") == TestTailnet.name)
        #expect(TailnetNames.magicDNSName(fromReverseLookup: "TEST-MAC.example-tailnet.ts.net") == TestTailnet.name)
        // A local DNS server or /etc/hosts may answer with names of its own.
        for name in ["router.example.com", "ts.net", "evil-ts.net", "100.64.0.5", "", "test mac.ts.net"] {
            #expect(TailnetNames.magicDNSName(fromReverseLookup: name) == nil, "\(name)")
        }
    }

    @Test func tailnetAddressesComeFromTheInterfacesIPv4First() {
        let interfaces = ["192.0.2.4", "[fd7a:115c:a1e0::5]", "10.0.0.7", "100.64.0.5", "[fd00::4]", "100.128.0.1"]
        #expect(TailnetNames.addresses(in: interfaces) == ["100.64.0.5", "[fd7a:115c:a1e0::5]"])
        #expect(TailnetNames(addresses: []).isAvailable == false)
        #expect(TestTailnet.names.isAvailable)
        // The local names leave tailnet addresses to these.
        #expect(LocalNetworkNames(localHostName: nil, addresses: interfaces).addresses == ["192.0.2.4", "10.0.0.7", "[fd00::4]", "100.128.0.1"])
    }

    @Test func pageAddressesAreTheNameThenIPv4() {
        #expect(TestTailnet.names.pageURLs(port: 48634).map(\.absoluteString) == [
            "https://test-mac.example-tailnet.ts.net:48634/", "https://100.64.0.5:48634/",
        ])
        #expect(TailnetNames(addresses: [TestTailnet.v4]).pageURLs(port: 48634).map(\.absoluteString) == ["https://100.64.0.5:48634/"])
    }

    /// A resolver whose sources count their calls.
    private final class Counted: Sendable {
        let addresses: Mutex<[String]>
        let reverse: Mutex<String?>
        let status: Mutex<Data?>
        let lookups = Mutex(0)
        let statusRuns = Mutex(0)

        init(addresses: [String], reverse: String?, status: Data?) {
            self.addresses = Mutex(addresses)
            self.reverse = Mutex(reverse)
            self.status = Mutex(status)
        }

        var resolver: TailnetNameResolver {
            TailnetNameResolver(sources: .init(
                interfaceAddresses: { ["192.0.2.4"] + self.addresses.withLock { $0 } },
                reverseLookup: { _ in
                    self.lookups.withLock { $0 += 1 }
                    return self.reverse.withLock { $0 }
                },
                status: {
                    self.statusRuns.withLock { $0 += 1 }
                    return self.status.withLock { $0 }
                }
            ))
        }
    }

    @Test func theResolverLooksUpOnceForTheSameAddresses() async {
        let sources = Counted(addresses: [TestTailnet.v4, TestTailnet.v6], reverse: TestTailnet.name + ".", status: nil)
        let resolver = sources.resolver
        // Nothing found yet: the addresses, no name, and no lookup.
        #expect(resolver.current() == TailnetNames(addresses: [TestTailnet.v4, TestTailnet.v6]))
        #expect(sources.lookups.withLock { $0 } == 0)

        #expect(await resolver.refresh() == TestTailnet.names)
        #expect(resolver.current() == TestTailnet.names)
        #expect(await resolver.refresh() == TestTailnet.names)
        #expect(sources.lookups.withLock { $0 } == 1)
        #expect(sources.statusRuns.withLock { $0 } == 0)

        // New addresses: the kept name no longer counts until it was looked up for them.
        sources.addresses.withLock { $0 = ["100.64.0.6"] }
        #expect(resolver.current() == TailnetNames(addresses: ["100.64.0.6"]))
        #expect(await resolver.refresh() == TailnetNames(addresses: ["100.64.0.6"], magicDNSName: TestTailnet.name))
        #expect(sources.lookups.withLock { $0 } == 2)

        // Off the tailnet: no addresses, no lookup.
        sources.addresses.withLock { $0 = [] }
        #expect(await resolver.refresh() == TailnetNames())
        #expect(sources.lookups.withLock { $0 } == 2)
    }

    @Test func theResolverAsksTailscaleWhenTheLookupFindsNothing() async {
        let sources = Counted(addresses: [TestTailnet.v4], reverse: "router.example.com", status: TestTailnet.status())
        #expect(await sources.resolver.refresh() == TailnetNames(addresses: [TestTailnet.v4], magicDNSName: TestTailnet.name))
        #expect(sources.lookups.withLock { $0 } == 1)
        #expect(sources.statusRuns.withLock { $0 } == 1)
    }

    @Test func aNameNotFoundIsLookedForAgainLater() async {
        let sources = Counted(addresses: [TestTailnet.v4], reverse: nil, status: nil)
        let resolver = sources.resolver
        let start = Date(timeIntervalSinceReferenceDate: 0)
        #expect(await resolver.refresh(now: start) == TailnetNames(addresses: [TestTailnet.v4]))
        sources.reverse.withLock { $0 = TestTailnet.name }
        // Not at once: a Mac without MagicDNS would look it up on every refresh.
        #expect(await resolver.refresh(now: start.addingTimeInterval(10)).magicDNSName == nil)
        #expect(sources.lookups.withLock { $0 } == 1)
        let later = start.addingTimeInterval(TailnetNameResolver.retryInterval + 1)
        #expect(await resolver.refresh(now: later).magicDNSName == TestTailnet.name)
        #expect(sources.lookups.withLock { $0 } == 2)
    }

    @Test func aSlowLookupCountsAsNone() async {
        let started = ContinuousClock.now
        let value: String? = await TailnetNameResolver.withTimeout(0.1) {
            Thread.sleep(forTimeInterval: 2)
            return "late"
        }
        #expect(value == nil)
        #expect(ContinuousClock.now - started < .seconds(1.5))
        // A long limit: while the tests keep the Mac busy the work may wait for a thread to run on.
        #expect(await TailnetNameResolver.withTimeout(300) { "soon" } == "soon")
    }

    /// The limit must not wait for a thread of the shared queue the work runs on: while the Mac
    /// is busy with more urgent work that queue gets no new thread, and the limit would end only
    /// after the work it was meant to cut short.
    @Test func aSlowLookupCountsAsNoneWhileTheSharedQueueIsBusy() async {
        let busy = Busy()
        let value: String? = await TailnetNameResolver.withTimeout(0.1) {
            for _ in 0..<ProcessInfo.processInfo.activeProcessorCount * 2 {
                DispatchQueue.global(qos: .default).async {
                    let end = ContinuousClock.now + .seconds(1)
                    while !busy.isOver, ContinuousClock.now < end {}
                }
            }
            Thread.sleep(forTimeInterval: 0.5)
            return "late"
        }
        busy.end()
        #expect(value == nil)
    }

    /// Keeps every processor busy until the test has its answer.
    private final class Busy: Sendable {
        private let over = Mutex(false)
        var isOver: Bool { over.withLock { $0 } }
        func end() { over.withLock { $0 = true } }
    }
}

@Suite struct NetworkReachTests {
    private let local = LocalNetworkNames(localHostName: "test-mac.local", addresses: ["192.168.1.4", "[fd00::4]"])
    private let subnets = [Subnet(address: "192.168.1.4", prefixLength: 24)!, Subnet(address: "fd00::4", prefixLength: 64)!]

    private func reach(local allowsLocal: Bool, tailscale allowsTailscale: Bool, tailnet: TailnetNames = TestTailnet.names) -> NetworkReach {
        NetworkReach(local: local, tailnet: tailnet, subnets: subnets, allowsLocalNetwork: allowsLocal, allowsTailscale: allowsTailscale)
    }

    @Test func subnetsHoldTheirAddresses() throws {
        let v4 = try #require(Subnet(address: "192.168.1.4", prefixLength: 24))
        #expect(v4.contains("192.168.1.200"))
        #expect(v4.contains("::ffff:192.168.1.9"))
        #expect(!v4.contains("192.168.2.1"))
        #expect(!v4.contains("fd00::1"))
        let narrow = try #require(Subnet(address: "10.0.0.130", prefixLength: 26))
        #expect(narrow.contains("10.0.0.190"))
        #expect(!narrow.contains("10.0.0.127"))
        let v6 = try #require(Subnet(address: "[fd00::4%en0]", prefixLength: 64))
        #expect(v6.contains("fd00::abcd"))
        #expect(!v6.contains("fd00:0:0:1::1"))
        #expect(Subnet(address: "192.168.1.4", prefixLength: 33) == nil)
        #expect(Subnet(address: "test-mac.local", prefixLength: 24) == nil)
    }

    @Test func eachPermissionAdmitsOnlyItsOwnPeers() {
        let neither = reach(local: false, tailscale: false)
        let localOnly = reach(local: true, tailscale: false)
        let tailscaleOnly = reach(local: false, tailscale: true)
        let both = reach(local: true, tailscale: true)
        #expect(localOnly.acceptsLocalOnly && neither.acceptsLocalOnly)
        #expect(!tailscaleOnly.acceptsLocalOnly && !both.acceptsLocalOnly)

        // This Mac itself, always.
        for rules in [neither, localOnly, tailscaleOnly, both] {
            #expect(rules.admits(peer: "127.0.0.1", localEndpoint: nil))
            #expect(rules.admits(peer: "::1", localEndpoint: nil))
            // Never an address on the internet.
            #expect(!rules.admits(peer: "203.0.113.9", localEndpoint: "192.168.1.4"))
        }

        // A machine on the local network, only while that is allowed.
        for peer in ["192.168.1.20", "fd00::20", "fe80::20%en0"] {
            #expect(!neither.admits(peer: peer, localEndpoint: "192.168.1.4"), "\(peer)")
            #expect(localOnly.admits(peer: peer, localEndpoint: "192.168.1.4"), "\(peer)")
            #expect(!tailscaleOnly.admits(peer: peer, localEndpoint: "192.168.1.4"), "\(peer)")
            #expect(both.admits(peer: peer, localEndpoint: "192.168.1.4"), "\(peer)")
        }

        // A machine on the tailnet, only while Tailscale is allowed, and on the tailnet address.
        for (peer, mine) in [("100.101.102.103", TestTailnet.v4), ("fd7a:115c:a1e0::9", "fd7a:115c:a1e0::5")] {
            #expect(!neither.admits(peer: peer, localEndpoint: mine), "\(peer)")
            #expect(!localOnly.admits(peer: peer, localEndpoint: mine), "\(peer)")
            #expect(tailscaleOnly.admits(peer: peer, localEndpoint: mine), "\(peer)")
            #expect(both.admits(peer: peer, localEndpoint: mine), "\(peer)")
            // Without the address it arrived on, while the Mac is on a tailnet.
            #expect(both.admits(peer: peer, localEndpoint: nil), "\(peer)")
            // Arrived on a local address: a network using the same range is not the tailnet.
            #expect(!both.admits(peer: peer, localEndpoint: "192.168.1.4"), "\(peer)")
        }
        // Off the tailnet, nobody comes from it.
        let offTailnet = reach(local: true, tailscale: true, tailnet: TailnetNames())
        #expect(!offTailnet.admits(peer: "100.101.102.103", localEndpoint: nil))
        #expect(!offTailnet.admits(peer: "100.101.102.103", localEndpoint: TestTailnet.v4))
    }

    @Test func withTailscaleAllowedLocalPeersMustBeOnTheMacsOwnSubnets() {
        // The system refuses routed peers only while Tailscale is not allowed; after that the
        // subnets do it, so a private address behind a router stays out.
        let localOnly = reach(local: true, tailscale: false)
        let both = reach(local: true, tailscale: true)
        #expect(localOnly.admits(peer: "10.1.2.3", localEndpoint: nil))
        #expect(!both.admits(peer: "10.1.2.3", localEndpoint: nil))
        #expect(!both.admits(peer: "fd00:1::20", localEndpoint: nil))
        #expect(both.admits(peer: "192.168.1.250", localEndpoint: nil))
    }

    @Test func theMacAnswersToTheNamesItsPermissionsOpen() {
        let port: UInt16 = 48634
        func host(_ text: String, _ rules: NetworkReach) -> Bool {
            BrowserHosts.allowedNetworkHost(text, port: port, reach: rules, extra: []) != nil
        }
        let localOnly = reach(local: true, tailscale: false)
        let tailscaleOnly = reach(local: false, tailscale: true)
        let both = reach(local: true, tailscale: true)
        let tailnetHosts = ["test-mac.example-tailnet.ts.net:48634", "TEST-MAC.example-tailnet.ts.net:48634", "100.64.0.5:48634",
                            "[fd7a:115c:a1e0::5]:48634"]
        let localHosts = ["test-mac.local:48634", "192.168.1.4:48634", "[fd00::4]:48634"]
        for text in tailnetHosts {
            #expect(!host(text, localOnly), "\(text)")
            #expect(host(text, tailscaleOnly), "\(text)")
            #expect(host(text, both), "\(text)")
        }
        for text in localHosts {
            #expect(host(text, localOnly), "\(text)")
            #expect(!host(text, tailscaleOnly), "\(text)")
            #expect(host(text, both), "\(text)")
        }
        for rules in [localOnly, tailscaleOnly, both] {
            #expect(host("localhost:48634", rules))
            // Not this Mac's, or not this port.
            for text in ["other-mac.example-tailnet.ts.net:48634", "100.64.0.6:48634", "test-mac.example-tailnet.ts.net:48632",
                         "test-mac.example-tailnet.ts.net", "example-tailnet.ts.net:48634"] {
                #expect(!host(text, rules), "\(text)")
            }
        }
        // The page's origin under the MagicDNS name is its own, and only over HTTPS.
        let authority = BrowserHosts.allowedNetworkHost("test-mac.example-tailnet.ts.net:48634", port: port, reach: both, extra: [])!
        #expect(BrowserHosts.isAllowedNetworkOrigin(["https://test-mac.example-tailnet.ts.net:48634"], host: authority, port: port))
        #expect(!BrowserHosts.isAllowedNetworkOrigin(["http://test-mac.example-tailnet.ts.net:48634"], host: authority, port: port))
        #expect(!BrowserHosts.isAllowedNetworkOrigin(["https://test-mac.local:48634"], host: authority, port: port))
        let policy = BrowserHosts.contentSecurityPolicy(host: authority, extra: [], secureOnly: true)
        #expect(policy.contains("connect-src 'self' wss://test-mac.example-tailnet.ts.net:48634;"))
    }

    @Test func theCertificateNamesTheMagicDNSNameOnlyWhileTailscaleIsAllowed() {
        #expect(reach(local: true, tailscale: false).certificateNames == ["test-mac.local", "localhost"])
        #expect(reach(local: true, tailscale: true).certificateNames == ["test-mac.local", TestTailnet.name, "localhost"])
        #expect(reach(local: false, tailscale: true).certificateNames == ["test-mac.local", TestTailnet.name, "localhost"])
        let unnamed = reach(local: true, tailscale: true, tailnet: TailnetNames(addresses: [TestTailnet.v4]))
        #expect(unnamed.certificateNames == ["test-mac.local", "localhost"])
    }

    @Test func pageAddressesFollowThePermissions() {
        let local = LocalNetworkNames(localHostName: "test-mac.local", addresses: ["10.0.0.7", "100.64.0.5"])
        func urls(_ allowsLocal: Bool, _ allowsTailscale: Bool) -> (local: [String], tailnet: [String]) {
            let rules = NetworkReach(local: local, tailnet: TestTailnet.names, allowsLocalNetwork: allowsLocal, allowsTailscale: allowsTailscale)
            return (rules.pageURLs(port: 48634).map(\.absoluteString), rules.tailnetPageURLs(port: 48634).map(\.absoluteString))
        }
        let localURLs = ["https://test-mac.local:48634/", "https://10.0.0.7:48634/"]
        let tailnetURLs = ["https://test-mac.example-tailnet.ts.net:48634/", "https://100.64.0.5:48634/"]
        #expect(urls(true, false) == (localURLs, []))
        #expect(urls(false, true) == ([], tailnetURLs))
        #expect(urls(true, true) == (localURLs, tailnetURLs))
        let access = BrowserNetworkAccess(port: 48634, pageURLs: [], tailnetPageURLs: tailnetURLs.map { URL(string: $0)! }, certificateFingerprint: "AA")
        #expect(access.pageURL?.absoluteString == tailnetURLs[0])
        #expect(access.tailnetPageURL?.absoluteString == tailnetURLs[0])
    }

    @Test func aPairingLinkOffersTheTailnetFirstThenTheLocalNetwork() {
        let local = LocalNetworkNames(localHostName: "test-mac.local", addresses: ["192.168.1.4", "10.0.0.7", "192.0.2.4", "[fd00::4]"])
        func texts(_ allowsTailscale: Bool) -> [String] {
            NetworkReach(local: local, tailnet: TestTailnet.names, allowsLocalNetwork: true, allowsTailscale: allowsTailscale)
                .pairingAddresses(port: 48637).map(\.text)
        }
        #expect(texts(true) == [
            "test-mac.example-tailnet.ts.net:48637", "100.64.0.5:48637", "[fd7a:115c:a1e0::5]:48637", "192.168.1.4:48637", "10.0.0.7:48637",
        ])
        #expect(texts(false) == ["192.168.1.4:48637", "10.0.0.7:48637"])
        let many = LocalNetworkNames(localHostName: nil, addresses: (1...9).map { "10.0.0.\($0)" })
        let capped = NetworkReach(local: many, tailnet: TestTailnet.names, allowsLocalNetwork: true, allowsTailscale: true).pairingAddresses(port: 48637)
        #expect(capped.count == Int(remoteMaxPairingAddresses()))
        #expect(capped.first?.host == TestTailnet.name)
    }
}

private extension PairingAddress {
    var text: String { remotePairingAddressText(address: self) }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct TailscaleServerTests {
    @Test func withOnlyTailscaleAllowedThePageIsServedUnderTheMagicDNSName() async throws {
        let network = try await BrowserNetwork(allowsLocalNetwork: false, allowsTailscale: true, tailnet: .fake(addresses: [TestTailnet.v4], name: TestTailnet.name))
        defer { network.cleanUp() }
        let port = network.port
        #expect(network.access.pageURLs.isEmpty)
        #expect(network.access.tailnetPageURLs.map(\.absoluteString) == ["https://\(TestTailnet.name):\(port)/", "https://100.64.0.5:\(port)/"])
        #expect(network.access.pageURL == network.access.tailnetPageURL)
        #expect(network.server.browserNetworkCertificate?.dnsNames == ["test-mac.local", TestTailnet.name, "localhost"])
        #expect(network.server.tailnetNames == TailnetNames(addresses: [TestTailnet.v4], magicDNSName: TestTailnet.name))

        #expect(try await network.get("/", host: "\(TestTailnet.name):\(port)").status == 200)
        #expect(try await network.get("/", host: "100.64.0.5:\(port)").status == 200)
        // The local network is not allowed, so its names are not answered.
        #expect(try await network.get("/", host: "test-mac.local:\(port)").status == 403)
        #expect(try await network.upgradeStatus(host: "\(TestTailnet.name):\(port)", origin: "https://\(TestTailnet.name):\(port)") == 101)
        #expect(try await network.upgradeStatus(host: "\(TestTailnet.name):\(port)", origin: "https://test-mac.local:\(port)") == 403)
    }

    @Test func turningTailscaleOnNamesTheMagicDNSNameAndOffKeepsTheCertificate() async throws {
        let network = try await BrowserNetwork(tailnet: .fake(addresses: [TestTailnet.v4], name: TestTailnet.name))
        defer { network.cleanUp() }
        let server = network.server
        let first = network.access.certificateFingerprint
        #expect(network.access.tailnetPageURLs.isEmpty)
        #expect(network.access.replacedFingerprint == nil)
        // The names are read whether Tailscale is allowed or not, for the app to show.
        try await eventually("the tailnet to be read") { server.tailnetNames.isAvailable }

        server.setAllowsTailscale(true)
        #expect(server.allowsTailscale)
        try await eventually("the page to be served on the tailnet") {
            if case .running(let access) = server.browserNetworkStatus { return !access.tailnetPageURLs.isEmpty }
            return false
        }
        guard case .running(let on) = server.browserNetworkStatus else { throw TestFailure("\(server.browserNetworkStatus)") }
        #expect(on.certificateFingerprint != first)
        #expect(on.replacedFingerprint == first)
        #expect(on.pageURL?.host() == "test-mac.local")
        #expect(on.tailnetPageURL?.host() == TestTailnet.name)
        #expect(server.listenerAcceptsLocalOnly == false)

        server.setAllowsTailscale(false)
        try await eventually("the page to be served on the local network only") {
            if case .running(let access) = server.browserNetworkStatus { return access.tailnetPageURLs.isEmpty }
            return false
        }
        guard case .running(let off) = server.browserNetworkStatus else { throw TestFailure("\(server.browserNetworkStatus)") }
        // The certificate that names more is kept: no second warning in browsers.
        #expect(off.certificateFingerprint == on.certificateFingerprint)
        try await eventually("the listener to accept local peers only again") { server.listenerAcceptsLocalOnly == true }
    }

    @Test func theListenerIsReplacedOnItsPortAndConnectedDevicesStay() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let session = try await loop.pair()
        defer { session.close() }
        let port = try #require(loop.server.listenerPort)
        #expect(loop.server.listenerAcceptsLocalOnly == true)

        loop.server.setAllowsTailscale(true)
        try await eventually("the listener to be replaced") { loop.server.listenerAcceptsLocalOnly == false }
        #expect(loop.server.listenerPort == port)
        #expect(loop.server.status.isRunning)
        // The device connected before is still connected, and a device connects again on the port.
        #expect(session.state == .connected)
        if case .running(_, let connected) = loop.server.status { #expect(connected == ["Test iPhone"]) }
        let again = try await RemoteSession.connect(to: session.mac, at: loop.endpoint, credentials: loop.credentials)
        again.close()
    }

    @Test func aTakenPortGivesWayToOneTheSystemChooses() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let taken = try #require(loop.server.listenerPort.flatMap { NWEndpoint.Port(rawValue: $0) })
        let second = try RemoteControlServer(
            registry: loop.registry, store: MemorySecureStore(), hostName: "Second Mac", port: taken, advertises: false
        )
        second.useTailnetResolver(.fake(addresses: []))
        try await second.start()
        defer { second.stop() }
        #expect(second.status.isRunning)
        #expect(second.listenerPort != nil)
        #expect(second.listenerPort != taken.rawValue)
    }

    @Test func aPairingLinkCarriesTheAddressesToTry() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let server = loop.server
        let port = try #require(server.listenerPort)
        server.useTailnetResolver(.fake(addresses: [TestTailnet.v4], name: TestTailnet.name))
        await server.refreshTailnet()

        func linkAddresses() throws -> [PairingAddress] {
            guard case .open(_, let uri, _, _) = try server.beginPairing() else { throw TestFailure("pairing did not open") }
            return try #require(remoteParsePairingUri(uri: uri)).addresses
        }
        // Without Tailscale: the local addresses this Mac has, if any, never the tailnet's.
        let local = try linkAddresses()
        #expect(local.allSatisfy { !remoteIsTailscaleAddress(address: $0.host) && $0.host != TestTailnet.name })
        #expect(local.allSatisfy { $0.port == port })

        server.setAllowsTailscale(true)
        try await eventually("the listener to be replaced") { server.listenerAcceptsLocalOnly == false }
        let withTailnet = try linkAddresses()
        #expect(withTailnet.prefix(2).map(\.host) == [TestTailnet.name, TestTailnet.v4])
        #expect(withTailnet.allSatisfy { $0.port == server.listenerPort })
        #expect(withTailnet.count <= Int(remoteMaxPairingAddresses()))
        server.cancelPairing()
    }
}
