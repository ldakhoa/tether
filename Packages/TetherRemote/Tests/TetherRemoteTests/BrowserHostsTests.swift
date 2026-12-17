import Foundation
import Testing
@testable import TetherRemoteHost

/// The rules for `Host` and `Origin` and the reading of extra host names, without a server.
struct BrowserHostsTests {
    private let listed = BrowserHostList(parsing: ["mac.example.ts.net", "proxy.example.com:8443"]).names

    private func host(_ text: String) -> BrowserHosts.Authority? {
        BrowserHosts.allowedHost(text, extra: listed)
    }

    private func origin(_ origins: [String], host text: String) throws -> Bool {
        let candidate = host(text)
        let host = try #require(candidate, "\(text) should be an allowed Host")
        return BrowserHosts.isAllowedOrigin(origins, host: host, extra: listed)
    }

    // MARK: Reading names

    @Test func readsNamesAsPeopleTypeThem() throws {
        let cases: [(String, String)] = [
            ("mac.example.ts.net", "mac.example.ts.net"),
            ("  Mac.Example.TS.net  ", "mac.example.ts.net"),
            ("https://mac.example.ts.net/", "mac.example.ts.net"),
            ("https://mac.example.ts.net:8443/some/path?query#fragment", "mac.example.ts.net:8443"),
            ("proxy.example.com:8443", "proxy.example.com:8443"),
            ("192.0.2.4", "192.0.2.4"),
            ("192.0.2.4:9000", "192.0.2.4:9000"),
            ("[fd00::1]:8443", "[fd00::1]:8443"),
            ("localhost", "localhost"),
            ("mac-mini", "mac-mini"),
        ]
        for (entry, expected) in cases {
            #expect(BrowserHostName(parsing: entry)?.description == expected, "\(entry)")
        }
        let invalid = [
            "", " ", "*.example.com", "mac..example.com", "mac.example.com.", "-mac.example.com", "mac_name.example.com",
            "user@mac.example.com", "mac.example.com:0", "mac.example.com:65536", "mac.example.com:", "mac.example.com:80:80",
            "fd00::1", "[not-ipv6]", "999.1.1.1", "1.2", "https://", "exa mple.com", "例え.jp",
        ]
        for entry in invalid {
            #expect(BrowserHostName(parsing: entry) == nil, "\(entry)")
        }
    }

    @Test func aListKeepsValidNamesOnceAndReportsTheRest() {
        let list = BrowserHostList(parsing: "mac.example.ts.net, MAC.example.ts.net  bad_name\nproxy.example.com:8443,,*.example.com")
        #expect(list.names.map(\.description) == ["mac.example.ts.net", "proxy.example.com:8443"])
        #expect(list.invalid == ["bad_name", "*.example.com"])
        #expect(BrowserHostList(parsing: "").names.isEmpty)
        #expect(BrowserHostList.entries(in: " a, b\tc\n") == ["a", "b", "c"])
    }

    // MARK: Host

    @Test func loopbackNamesAreAllowedOnAnyPort() {
        for text in ["localhost", "localhost:1", "LOCALHOST:5555", "127.0.0.1:80", "[::1]", "[::1]:9000"] {
            #expect(host(text) != nil, "\(text)")
        }
    }

    @Test func listedNamesNeedTheirPort() {
        #expect(host("mac.example.ts.net") != nil)
        #expect(host("mac.example.ts.net:12345") != nil, "an entry without a port allows any")
        #expect(host("proxy.example.com:8443") != nil)
        #expect(host("proxy.example.com:9443") == nil)
        #expect(host("proxy.example.com") == nil, "no port in Host means 80 or 443, not 8443")
        #expect(BrowserHosts.allowedHost("proxy.example.com", extra: BrowserHostList(parsing: ["proxy.example.com:443"]).names) != nil)
    }

    @Test func everythingElseIsRefused() {
        for text in ["evil.example", "evil.example:80", "192.0.2.4", "127.0.0.2:80", "localhost.", "mac.example.ts.net.", "", "a@localhost", "[::2]"] {
            #expect(host(text) == nil, "\(text)")
        }
        #expect(BrowserHosts.allowedHost("mac.example.ts.net", extra: []) == nil)
    }

    // MARK: Origin

    @Test func aLoopbackOriginMustBeThePagesOwn() throws {
        #expect(try origin(["http://localhost:4000"], host: "localhost:4000"))
        #expect(try origin(["http://127.0.0.1:4000"], host: "127.0.0.1:4000"))
        #expect(try origin(["http://localhost"], host: "localhost"))
        // Through an SSH forward on another port.
        #expect(try origin(["http://localhost:9000"], host: "localhost:9000"))
        // Another port, another loopback name, or no port where Host has one: another origin.
        #expect(try !origin(["http://localhost:4001"], host: "localhost:4000"))
        #expect(try !origin(["http://127.0.0.1:4000"], host: "localhost:4000"))
        #expect(try !origin(["http://localhost"], host: "localhost:4000"))
        // A Host without a port (not from a browser, or from a proxy that dropped it): names only.
        #expect(try origin(["http://localhost:4000"], host: "localhost"))
        #expect(try !origin(["http://127.0.0.1:4000"], host: "localhost"))
    }

    @Test func aListedOriginNeedsHTTPS() throws {
        #expect(try origin(["https://mac.example.ts.net"], host: "mac.example.ts.net"))
        #expect(try origin(["https://mac.example.ts.net:443"], host: "mac.example.ts.net"))
        #expect(try origin(["https://proxy.example.com:8443"], host: "proxy.example.com:8443"))
        #expect(try !origin(["http://mac.example.ts.net"], host: "mac.example.ts.net"))
        #expect(try !origin(["http://proxy.example.com:8443"], host: "proxy.example.com:8443"))
        // The wrong port for the entry.
        #expect(try !origin(["https://proxy.example.com"], host: "proxy.example.com:8443"))
        #expect(try !origin(["https://proxy.example.com:9443"], host: "proxy.example.com:8443"))
    }

    @Test func aProxyMayReplaceHostWithItsUpstream() throws {
        #expect(try origin(["https://mac.example.ts.net"], host: "localhost:4000"))
        #expect(try origin(["https://mac.example.ts.net"], host: "127.0.0.1:4000"))
        // But not one listed name for another.
        #expect(try !origin(["https://mac.example.ts.net"], host: "proxy.example.com:8443"))
        #expect(try !origin(["https://proxy.example.com:8443"], host: "mac.example.ts.net"))
    }

    @Test func malformedOrMissingOriginsAreRefused() throws {
        let bad = [
            [], ["null"], ["https://evil.example"], ["http://localhost:4000/"], ["http://localhost:4000/path"], ["ws://localhost:4000"],
            ["file://"], ["http://localhost:4000", "http://localhost:4000"], ["http://user@localhost:4000"], ["http://"],
            ["http://localhost:4000?x"], ["https://evil.example.mac.example.ts.net"],
        ]
        for origins in bad {
            #expect(try !origin(origins, host: "localhost:4000"), "\(origins)")
        }
    }

    // MARK: Content-Security-Policy

    @Test func thePolicyNamesTheWebSocketOfThePagesOwnHostAndTheListedNames() throws {
        let local = BrowserHosts.contentSecurityPolicy(host: host("localhost:4000"), extra: [])
        #expect(local.contains("connect-src 'self' ws://localhost:4000 wss://localhost:4000;"))
        #expect(local.contains("script-src 'self' 'wasm-unsafe-eval'"))
        #expect(local.contains("frame-ancestors 'none'"))

        let proxied = BrowserHosts.contentSecurityPolicy(host: host("localhost:4000"), extra: listed)
        #expect(proxied.contains("connect-src 'self' ws://localhost:4000 wss://localhost:4000 wss://mac.example.ts.net:* wss://proxy.example.com:8443;"))

        // No IPv6 sources: CSP has no syntax for them.
        let v6 = BrowserHosts.contentSecurityPolicy(host: host("[::1]:4000"), extra: [])
        #expect(v6.contains("connect-src 'self';"))
        #expect(BrowserHosts.contentSecurityPolicy(host: nil, extra: []).contains("connect-src 'self';"))
    }

    // MARK: The local network listener

    private let names = LocalNetworkNames(localHostName: "Test-Mac.local", addresses: ["192.0.2.4", "[fd00::4]"])

    /// The page server's rules with only the local network allowed.
    private func localOnly(_ names: LocalNetworkNames) -> NetworkReach {
        NetworkReach(local: names, allowsLocalNetwork: true, allowsTailscale: false)
    }

    private func networkHost(_ text: String, port: UInt16 = 48634) -> BrowserHosts.Authority? {
        BrowserHosts.allowedNetworkHost(text, port: port, reach: localOnly(names), extra: listed)
    }

    private func networkOrigin(_ origins: [String], host text: String, port: UInt16 = 48634) throws -> Bool {
        let host = try #require(networkHost(text, port: port), "\(text) should be an allowed Host")
        return BrowserHosts.isAllowedNetworkOrigin(origins, host: host, port: port)
    }

    @Test func theNetworkListenerAnswersToTheMacsOwnNamesOnItsPort() {
        #expect(names.localHostName == "test-mac.local")
        let allowed = [
            "test-mac.local:48634", "TEST-MAC.LOCAL:48634", "192.0.2.4:48634", "[fd00::4]:48634", "localhost:48634", "127.0.0.1:48634",
            "[::1]:48634", "mac.example.ts.net:48634",
            // A loopback name without a port, as some clients on the Mac send it.
            "localhost",
        ]
        for text in allowed {
            #expect(networkHost(text) != nil, "\(text)")
        }
        let refused = [
            // Not this Mac's: a page that points its own name at the Mac (DNS rebinding).
            "evil.example:48634", "other-mac.local:48634", "192.0.2.5:48634", "[fd00::5]:48634", "test-mac.local.:48634",
            // Another port, or none (443).
            "test-mac.local:48632", "test-mac.local", "192.0.2.4", "localhost:48632",
            // A listed name whose entry names another port.
            "proxy.example.com:48634", "proxy.example.com:8443",
            // Not a host.
            "", "user@test-mac.local:48634", "test-mac.local:0",
        ]
        for text in refused {
            #expect(networkHost(text) == nil, "\(text)")
        }
        // The addresses are those of the moment: one that is gone no longer counts.
        let later = LocalNetworkNames(localHostName: "test-mac.local", addresses: ["192.0.2.9"])
        #expect(BrowserHosts.allowedNetworkHost("192.0.2.4:48634", port: 48634, reach: localOnly(later), extra: []) == nil)
        #expect(BrowserHosts.allowedNetworkHost("192.0.2.9:48634", port: 48634, reach: localOnly(later), extra: []) != nil)
        // A Mac without a local host name still answers to its addresses.
        let unnamed = LocalNetworkNames(localHostName: nil, addresses: ["192.0.2.4"])
        #expect(BrowserHosts.allowedNetworkHost("192.0.2.4:48634", port: 48634, reach: localOnly(unnamed), extra: []) != nil)
        #expect(BrowserHosts.allowedNetworkHost(".local:48634", port: 48634, reach: localOnly(unnamed), extra: []) == nil)
    }

    @Test func theNetworkListenerTakesOnlyItsOwnHTTPSOrigin() throws {
        #expect(try networkOrigin(["https://test-mac.local:48634"], host: "test-mac.local:48634"))
        #expect(try networkOrigin(["https://192.0.2.4:48634"], host: "192.0.2.4:48634"))
        #expect(try networkOrigin(["https://[fd00::4]:48634"], host: "[fd00::4]:48634"))
        #expect(try networkOrigin(["https://localhost:48634"], host: "localhost"))
        let refused: [(origins: [String], host: String)] = [
            // Plain http, even under the same name.
            (["http://test-mac.local:48634"], "test-mac.local:48634"),
            // Another name of the same Mac is another origin.
            (["https://192.0.2.4:48634"], "test-mac.local:48634"),
            (["https://test-mac.local:48634"], "localhost:48634"),
            // Another port, or the scheme's default.
            (["https://test-mac.local:48632"], "test-mac.local:48634"),
            (["https://test-mac.local"], "test-mac.local:48634"),
            // Other origins and malformed ones.
            (["https://evil.example"], "test-mac.local:48634"),
            (["null"], "test-mac.local:48634"),
            (["https://test-mac.local:48634/"], "test-mac.local:48634"),
            ([], "test-mac.local:48634"),
            (["https://test-mac.local:48634", "https://test-mac.local:48634"], "test-mac.local:48634"),
        ]
        for (origins, host) in refused {
            #expect(try !networkOrigin(origins, host: host), "\(origins) for \(host)")
        }
    }

    @Test func theNetworkPolicyNamesOnlyTheSecureWebSocket() throws {
        let host = try #require(networkHost("test-mac.local:48634"))
        let policy = BrowserHosts.contentSecurityPolicy(host: host, extra: listed, secureOnly: true)
        #expect(policy.contains("connect-src 'self' wss://test-mac.local:48634;"))
        #expect(!policy.contains("ws://"))
        #expect(!policy.contains("mac.example.ts.net"))
    }

    @Test func pageAddressesAndCertificateNamesComeFromTheMacsNames() {
        let names = LocalNetworkNames(localHostName: "test-mac.local", addresses: ["192.0.2.4", "10.0.0.7", "100.64.0.1", "[fd00::4]"])
        #expect(names.certificateNames == ["test-mac.local", "localhost"])
        // The .local name first, then IPv4 addresses on the local network (192.0.2.0/24 is not a
        // private range, so it is left out like any routed address).
        #expect(names.pageURLs(port: 48634).map(\.absoluteString) == ["https://test-mac.local:48634/", "https://10.0.0.7:48634/"])
        let unnamed = LocalNetworkNames(localHostName: "not a name", addresses: [])
        #expect(unnamed.localHostName == nil)
        #expect(unnamed.certificateNames == ["localhost"])
        #expect(unnamed.pageURLs(port: 48634).isEmpty)
    }
}
