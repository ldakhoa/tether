#if os(macOS)
import Foundation
import Network
import Synchronization

/// A host name the browser page may be reached under besides this Mac's loopback names: the
/// name of an HTTPS reverse proxy the person runs in front of the page, such as
/// `mac-name.example.ts.net`, optionally with a port.
///
/// Listing a name is what lets requests that carry it in `Host` and `Origin` through. A name that
/// is not listed is refused, which is the defence against DNS rebinding: a web page that points
/// its own name at 127.0.0.1 can never put that name in this list.
public struct BrowserHostName: Hashable, Sendable, CustomStringConvertible {
    /// Lowercased. An IPv6 address keeps its brackets (`[fd00::1]`).
    public let host: String
    /// The port the name must be used with, or nil for any port.
    public let port: UInt16?

    public init?(host: String, port: UInt16? = nil) {
        guard let normalized = BrowserHosts.validHost(host), port != 0 else { return nil }
        self.host = normalized
        self.port = port
    }

    /// Reads one entry as a person types it: surrounding space, letter case, a scheme
    /// (`https://`) and anything from the first `/`, `?` or `#` on are ignored, so a pasted
    /// address works. Nil when what is left is not a host name, an IP address or `name:port`.
    public init?(parsing entry: String) {
        var text = entry.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let scheme = text.range(of: "://") {
            text = String(text[scheme.upperBound...])
        }
        if let end = text.firstIndex(where: { $0 == "/" || $0 == "?" || $0 == "#" }) {
            text = String(text[..<end])
        }
        guard let authority = BrowserHosts.Authority(parsing: text) else { return nil }
        self.init(host: authority.host, port: authority.port)
    }

    /// `name` or `name:port`.
    public var description: String {
        port.map { "\(host):\($0)" } ?? host
    }
}

/// The extra host names a person entered, read with `BrowserHostName(parsing:)`: the valid ones
/// in order without repeats, and the entries that were not names, to show as such.
public struct BrowserHostList: Sendable, Equatable {
    public var names: [BrowserHostName]
    public var invalid: [String]

    public init(names: [BrowserHostName] = [], invalid: [String] = []) {
        self.names = names
        self.invalid = invalid
    }

    /// Reads each entry; empty entries are skipped.
    public init(parsing entries: [String]) {
        var names: [BrowserHostName] = []
        var invalid: [String] = []
        for entry in entries {
            let trimmed = entry.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if let name = BrowserHostName(parsing: trimmed) {
                if !names.contains(name) { names.append(name) }
            } else if !invalid.contains(trimmed) {
                invalid.append(trimmed)
            }
        }
        self.init(names: names, invalid: invalid)
    }

    /// Reads names separated by commas, spaces or new lines, as a text field takes them.
    public init(parsing text: String) {
        self.init(parsing: BrowserHostList.entries(in: text))
    }

    /// The entries of a text of names separated by commas, spaces or new lines.
    public static func entries(in text: String) -> [String] {
        text.split { $0 == "," || $0.isWhitespace }.map(String.init)
    }
}

/// The rules for which `Host` and `Origin` headers browser access accepts. Pure functions, so
/// they can be tested without a server.
///
/// - Host: one of the loopback names `localhost`, `127.0.0.1` and `[::1]` with any port or none
///   (an SSH forward may use any local port on the other machine), or a listed name, whose port
///   must match when the entry gives one.
/// - Origin of a WebSocket upgrade: exactly one header, `http://` or `https://` and a host that
///   passes the Host rule. Plain `http` only for the loopback names: a listed name has to come
///   over HTTPS (browsers give a page video decoding only in a secure context anyway). And it must
///   be the page's own origin:
///   - a loopback origin must equal the request's `Host` (same name, same port), so a page served
///     by some other program on another localhost port cannot open the socket. Only when `Host`
///     has no port are the names alone compared: browsers always send a port that is not the
///     scheme's default, and a local proxy that drops it is the person's own;
///   - a listed origin must equal the request's `Host`, or the `Host` must be a loopback name:
///     some reverse proxies replace `Host` with the address they forward to
///     (`localhost:<port>`), and the browser still names the proxy in `Origin`.
enum BrowserHosts {
    /// The names that always reach the page. The page links to the first.
    static let loopbackNames: Set<String> = ["localhost", "127.0.0.1", "[::1]"]

    /// A `host[:port]` as it appears in `Host`, in an origin or in an entry.
    struct Authority: Equatable {
        var host: String
        var port: UInt16?

        /// Lowercases and splits `host[:port]`; IPv6 addresses must be in brackets. Nil for an
        /// empty host, a bad port or anything with user info.
        init?(parsing text: String) {
            let text = text.lowercased()
            guard !text.isEmpty, !text.contains("@") else { return nil }
            var host: Substring
            var portText: Substring?
            if text.hasPrefix("[") {
                guard let close = text.firstIndex(of: "]") else { return nil }
                host = text[...close]
                let rest = text[text.index(after: close)...]
                if !rest.isEmpty {
                    guard rest.first == ":" else { return nil }
                    portText = rest.dropFirst()
                }
            } else {
                let parts = text.split(separator: ":", omittingEmptySubsequences: false)
                guard parts.count <= 2 else { return nil }
                host = parts[0]
                if parts.count == 2 { portText = parts[1] }
            }
            guard !host.isEmpty else { return nil }
            self.host = String(host)
            if let portText {
                guard !portText.isEmpty, portText.count <= 5, portText.allSatisfy(\.isASCII), portText.allSatisfy(\.isNumber),
                      let port = UInt16(portText), port != 0
                else { return nil }
                self.port = port
            }
        }

        init(host: String, port: UInt16?) {
            self.host = host
            self.port = port
        }

        var isLoopback: Bool { BrowserHosts.loopbackNames.contains(host) }

        /// `host` or `host:port`.
        var text: String { port.map { "\(host):\($0)" } ?? host }
    }

    /// An origin, `scheme://host[:port]`.
    struct Origin: Equatable {
        var scheme: String
        var authority: Authority

        /// The port the origin's scheme uses when it names none.
        var effectivePort: UInt16 { authority.port ?? (scheme == "https" ? 443 : 80) }

        /// Nil unless it is exactly `http://` or `https://` and an authority, with nothing after
        /// it (no path, not even `/`). `null` and other schemes are nil.
        init?(parsing text: String) {
            let lowered = text.lowercased()
            let scheme: String
            if lowered.hasPrefix("http://") {
                scheme = "http"
            } else if lowered.hasPrefix("https://") {
                scheme = "https"
            } else {
                return nil
            }
            let rest = lowered.dropFirst(scheme.count + 3)
            guard !rest.contains("/"), !rest.contains("?"), !rest.contains("#"),
                  let authority = Authority(parsing: String(rest))
            else { return nil }
            self.scheme = scheme
            self.authority = authority
        }
    }

    /// The host part lowercased if it is a DNS name, an IPv4 address or a bracketed IPv6
    /// address; nil otherwise. A trailing dot, wildcards and empty labels are refused.
    static func validHost(_ text: String) -> String? {
        let host = text.lowercased()
        if host.hasPrefix("[") {
            guard host.hasSuffix("]"), IPv6Address(String(host.dropFirst().dropLast())) != nil else { return nil }
            return host
        }
        guard !host.isEmpty, host.utf8.count <= 253 else { return nil }
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        let allowed = Set("abcdefghijklmnopqrstuvwxyz0123456789-")
        for label in labels {
            guard (1...63).contains(label.count), label.allSatisfy(allowed.contains), label.first != "-", label.last != "-" else {
                return nil
            }
        }
        // All digits and dots must be a whole IPv4 address, not "1.2" or "999.1.1.1".
        if labels.allSatisfy({ $0.allSatisfy(\.isNumber) }), IPv4Address(host) == nil || labels.count != 4 {
            return nil
        }
        return host
    }

    /// Whether `authority` is one the page may be reached under. `missingPortMeans` are the
    /// ports a missing port may stand for: the scheme's default for an origin; for `Host`, whose
    /// scheme the server cannot see behind a proxy, 80 or 443.
    static func isAllowed(_ authority: Authority, extra: [BrowserHostName], missingPortMeans: Set<UInt16>) -> Bool {
        if authority.isLoopback { return true }
        return extra.contains { name in
            guard name.host == authority.host else { return false }
            guard let required = name.port else { return true }
            if let port = authority.port { return port == required }
            return missingPortMeans.contains(required)
        }
    }

    /// The parsed `Host` header if it is allowed, else nil.
    static func allowedHost(_ header: String, extra: [BrowserHostName]) -> Authority? {
        guard let authority = Authority(parsing: header.trimmingCharacters(in: .whitespaces)),
              validHost(authority.host) != nil,
              isAllowed(authority, extra: extra, missingPortMeans: [80, 443])
        else { return nil }
        return authority
    }

    /// Whether a WebSocket upgrade whose `Host` is `host` (already allowed) may come from
    /// `origins`, the values of its `Origin` headers. See the rules above.
    static func isAllowedOrigin(_ origins: [String], host: Authority, extra: [BrowserHostName]) -> Bool {
        guard origins.count == 1, let origin = Origin(parsing: origins[0].trimmingCharacters(in: .whitespaces)) else { return false }
        let authority = origin.authority
        guard validHost(authority.host) != nil,
              isAllowed(authority, extra: extra, missingPortMeans: [origin.effectivePort])
        else { return false }
        if origin.scheme == "http", !authority.isLoopback { return false }
        // Browsers always put a port that is not the scheme's default in `Host`. A `Host` without
        // one comes from another client or from a proxy that dropped it, so only names compare.
        let sameOrigin = authority.host == host.host && host.port.map { $0 == origin.effectivePort } ?? true
        if authority.isLoopback { return sameOrigin }
        return sameOrigin || host.isLoopback
    }

    // MARK: The local network listener

    /// The `Host` rule of the HTTPS listener other machines use (see
    /// `WebClientServer.Scope.network`). The parsed header if it is allowed, else nil.
    ///
    /// The host must be one this Mac answers to under the permissions in `reach`: its `.local`
    /// name or one of its local addresses now when the local network is allowed, its MagicDNS name
    /// or one of its tailnet addresses when Tailscale is; or a loopback name, or a listed name
    /// (whose port, if the entry gives one, must be this listener's). Any other name is refused,
    /// which keeps the defence against DNS rebinding: a web page that points its own name at this
    /// Mac cannot get its name past this rule. The port must be the listener's own. A `Host`
    /// without one means 443, except with a loopback name: browsers always send a port that is not
    /// the scheme's default, and some other clients on this Mac (Network.framework's WebSocket
    /// client among them) leave it out.
    static func allowedNetworkHost(_ header: String, port: UInt16, reach: NetworkReach, extra: [BrowserHostName]) -> Authority? {
        guard let authority = Authority(parsing: header.trimmingCharacters(in: .whitespaces)),
              validHost(authority.host) != nil,
              authority.port.map({ $0 == port }) ?? (port == 443 || authority.isLoopback)
        else { return nil }
        let host = authority.host
        let allowed = authority.isLoopback
            || reach.answers(to: host)
            || extra.contains { $0.host == host && ($0.port == nil || $0.port == port) }
        return allowed ? authority : nil
    }

    /// Whether a WebSocket upgrade on the local network listener, whose `Host` is `host` (already
    /// allowed by `allowedNetworkHost`), may come from `origins`: exactly one, `https://`, and the
    /// same origin as `Host` (same name, and this listener's port, which `Host` names too unless
    /// it is a loopback name without one).
    static func isAllowedNetworkOrigin(_ origins: [String], host: Authority, port: UInt16) -> Bool {
        guard origins.count == 1, let origin = Origin(parsing: origins[0].trimmingCharacters(in: .whitespaces)),
              origin.scheme == "https"
        else { return false }
        return origin.authority.host == host.host && origin.effectivePort == port && host.port.map { $0 == port } ?? true
    }

    /// The page's Content-Security-Policy for a request whose allowed `Host` is `host` (nil for
    /// error responses). `connect-src` names the WebSocket explicitly, `ws://` and `wss://` to the
    /// request's own host and `wss://` to every listed name, instead of relying on `'self'`
    /// covering WebSocket schemes, which older browsers do not do. With `secureOnly` (the local
    /// network listener, which serves HTTPS only) it names `wss://` to the request's own host and
    /// nothing else. (CSP has no syntax for IPv6 addresses, so a page opened as `[::1]` relies on
    /// `'self'`.)
    ///
    /// A fleet hub serves the same page under its own policy, `page_policy` in
    /// `Core/crates/tether-hub/src/http.rs`: the two must allow the same page, so change them
    /// together.
    static func contentSecurityPolicy(host: Authority?, extra: [BrowserHostName], secureOnly: Bool = false) -> String {
        var connect = ["'self'"]
        if let host, !host.host.hasPrefix("[") {
            connect += secureOnly ? ["wss://\(host.text)"] : ["ws://\(host.text)", "wss://\(host.text)"]
        }
        let extra = secureOnly ? [] : extra
        for name in extra where !name.host.hasPrefix("[") {
            let source = "wss://\(name.host):\(name.port.map(String.init) ?? "*")"
            if !connect.contains(source) { connect.append(source) }
        }
        return [
            "default-src 'self'",
            "script-src 'self' 'wasm-unsafe-eval'",
            "connect-src \(connect.joined(separator: " "))",
            "img-src 'self' blob: data:",
            "media-src 'self' blob:",
            "style-src 'self'",
            "object-src 'none'",
            "base-uri 'none'",
            "form-action 'none'",
            "frame-ancestors 'none'",
        ].joined(separator: "; ")
    }
}

/// The extra host names of a running server, shared by its page server and read on every
/// request, so a change applies at once.
final class BrowserHostPolicy: Sendable {
    private let names: Mutex<[BrowserHostName]>

    init(_ names: [BrowserHostName]) {
        self.names = Mutex(names)
    }

    var extra: [BrowserHostName] {
        get { names.withLock { $0 } }
        set { names.withLock { $0 = newValue } }
    }
}
#endif
