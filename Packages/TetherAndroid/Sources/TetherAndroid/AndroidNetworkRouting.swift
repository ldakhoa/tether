import CryptoKit
import Foundation
import TetherCore

/// Puts an Android emulator on Tether's capture proxy and makes it trust Tether's certificate,
/// all over adb, without changing the emulator's system image.
///
/// The route is Android's global HTTP proxy setting pointed at 10.0.2.2, the emulator's alias for
/// this Mac's loopback interface, so the proxy listens on loopback only. (`adb reverse` would
/// need an adb server; Tether talks to the emulator's adbd directly.) Apps that follow the system
/// proxy use it from their next connection, apps already running included. Android does not fall
/// back to a direct connection when the proxy is gone, so the setting comes off when capture
/// stops, and a session that opens and finds a route of Tether's whose proxy no longer listens
/// takes it off (`clearIfStale`). A marker file on the device records the value Tether set.
///
/// The certificate goes into the system store when the image lets the shell become root (`su`,
/// as on `google_apis` images, or adbd already running as root) and the store is a directory
/// (Android 13 and older): a tmpfs over `/system/etc/security/cacerts` holding the image's
/// certificates and Tether's. It lasts until the emulator restarts and writes nothing to the
/// image. Every app that trusts system certificates then trusts Tether's. Otherwise the
/// certificate is copied to Downloads and a person installs it as a user certificate, which only
/// apps that trust user certificates (Chrome, debug builds that allow them) accept.
struct AndroidNetworkRouting: Sendable {
    /// Runs a command in the emulator's shell.
    typealias Shell = @Sendable (String) async throws -> ShellResult

    /// This Mac's loopback interface as an emulator reaches it.
    static let hostAlias = "10.0.2.2"
    /// The proxy value Tether set, so it can tell its own route from one a person set.
    static let markerPath = "/data/local/tmp/tether-network-route"
    static let certificatePath = "/data/local/tmp/tether-ca.pem"
    static let downloadPath = "/sdcard/Download/Tether-CA.crt"
    static let systemStore = "/system/etc/security/cacerts"
    /// From Android 14 the system certificates live in an APEX each app mounts for itself.
    static let lastAPILevelWithSystemStoreDirectory = 33

    let shell: Shell
    /// `ro.build.version.sdk`; 0 when unknown.
    let apiLevel: Int

    // MARK: Route

    /// Trusts the certificate as far as the image allows, then sets the proxy. Returns the step a
    /// person must still do for HTTPS, or nil when the certificate is trusted.
    func apply(_ route: NetworkRoute) async throws -> String? {
        let value = try Self.proxyValue(route)
        let pem: String
        do {
            pem = try String(contentsOf: route.certificateURL, encoding: .utf8)
        } catch {
            throw DeviceError.operationFailed(
                "Could not read the certificate \(route.certificateURL.lastPathComponent), so the emulator cannot trust it.")
        }
        let step = try await trust(pem: pem)
        try await run(Self.setProxyCommand(value), operation: "to set the emulator's proxy")
        return step
    }

    /// Takes the emulator off the proxy when the setting is still Tether's, whatever the port.
    func remove() async throws {
        try await run(Self.clearProxyCommand, operation: "to take the emulator off the proxy")
    }

    /// Takes off a route Tether left behind (the app quit or the emulator stopped while
    /// capturing) whose proxy no longer listens on this Mac. Never throws.
    func clearIfStale(isListening: @Sendable (Int) -> Bool) async {
        guard let result = try? await shell(Self.readRouteCommand), result.succeeded else { return }
        let parts = result.output.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        guard parts.count == 2, !parts[0].isEmpty else { return }
        let (marker, current) = (parts[0], parts[1])
        if marker == current, let port = marker.split(separator: ":").last.flatMap({ Int($0) }), isListening(port) {
            return
        }
        // Gone, or a person changed the setting since: the clear command keeps a value that is not ours.
        try? await remove()
    }

    static func proxyValue(_ route: NetworkRoute) throws -> String {
        let host = route.proxyHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, host.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "." || $0 == "-" }) else {
            throw DeviceError.operationFailed("The proxy address \"\(route.proxyHost)\" is not a host name or IPv4 address.")
        }
        guard (1...65535).contains(route.proxyPort) else {
            throw DeviceError.operationFailed("The proxy port \(route.proxyPort) is not between 1 and 65535.")
        }
        return "\(host):\(route.proxyPort)"
    }

    static func setProxyCommand(_ value: String) -> String {
        let quoted = AndroidParsing.shellQuoted(value)
        // If the shell disconnects after changing the proxy, a retry still knows which value is ours.
        return "echo \(quoted) > \(markerPath) && settings put global http_proxy \(quoted)"
    }

    /// Clears the setting only when it is the value in the marker; `:0` takes effect at once,
    /// where deleting alone leaves the proxy in use until the next restart. Keep the marker if
    /// the setting cannot be read or if the device still reports our proxy after the reset.
    static let clearProxyCommand =
        "[ -e \(markerPath) ] || exit 0; "
        + "m=$(cat \(markerPath)) || exit 1; "
        + "current=$(settings get global http_proxy) || exit 1; "
        + "if [ -n \"$m\" ] && [ \"$current\" = \"$m\" ]; then "
        + "settings put global http_proxy :0 && settings delete global http_proxy >/dev/null || exit 1; "
        + "current=$(settings get global http_proxy) || exit 1; "
        + "[ \"$current\" != \"$m\" ] || exit 1; fi; "
        + "rm -f \(markerPath)"

    /// "marker|current setting", or nothing without a marker.
    static let readRouteCommand =
        "m=$(cat \(markerPath) 2>/dev/null); [ -z \"$m\" ] || echo \"$m|$(settings get global http_proxy)\""

    // MARK: Certificate

    /// How the shell can act as root, if at all.
    enum RootAccess: String, Sendable {
        case root
        case su
        case none
    }

    static let rootAccessCommand =
        "if [ \"$(id -u)\" = 0 ]; then echo root; elif su 0 id -u 2>/dev/null | grep -qx 0; then echo su; else echo none; fi"

    private func trust(pem: String) async throws -> String? {
        let name = try Self.systemStoreName(pem: pem)
        try await run(Self.uploadCommand(pem: pem), operation: "to copy Tether's certificate to the emulator")
        if apiLevel <= Self.lastAPILevelWithSystemStoreDirectory {
            let access = try await shell(Self.rootAccessCommand).output
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if let command = Self.systemTrustCommand(access: RootAccess(rawValue: access) ?? .none, fileName: name),
                let result = try? await shell(command), result.succeeded, result.output.contains("trusted")
            {
                return nil
            }
        }
        try await run(Self.offerCommand, operation: "to copy Tether's certificate to the emulator's Downloads")
        return Self.personStep(apiLevel: apiLevel)
    }

    static func uploadCommand(pem: String) -> String {
        "printf '%s\\n' \(AndroidParsing.shellQuoted(pem.trimmingCharacters(in: .whitespacesAndNewlines))) > \(certificatePath) && chmod 644 \(certificatePath)"
    }

    static let offerCommand = "mkdir -p /sdcard/Download && cp \(certificatePath) \(downloadPath)"

    /// Adds the certificate to the system store under a tmpfs, as root; nil without root.
    static func systemTrustCommand(access: RootAccess, fileName: String) -> String? {
        let d = systemStore
        let keep = "/data/local/tmp/tether-cacerts"
        let script = [
            "d=\(d); f=$d/\(fileName); src=\(certificatePath)",
            "if cmp -s $src $f; then echo trusted; exit 0; fi",
            "if ! grep -q \" $d tmpfs \" /proc/mounts; then",
            "rm -rf \(keep) && mkdir -p \(keep) && cp -p $d/* \(keep)/ || exit 1",
            "mount -t tmpfs tmpfs $d || exit 1",
            "cp -p \(keep)/* $d/",
            "if [ \"$(ls $d | wc -l)\" -lt \"$(ls \(keep) | wc -l)\" ]; then umount $d; rm -rf \(keep); exit 1; fi",
            "rm -rf \(keep)",
            "fi",
            "cp $src $f && chown root:root $f && chmod 644 $f && chmod 755 $d && chcon u:object_r:system_file:s0 $d $d/* && echo trusted",
        ].joined(separator: "\n")
        switch access {
        case .root: return "sh -c \(AndroidParsing.shellQuoted(script))"
        case .su: return "su 0 sh -c \(AndroidParsing.shellQuoted(script))"
        case .none: return nil
        }
    }

    /// The one sentence `network_status` and the Network tab show when a person must install
    /// the certificate.
    static func personStep(apiLevel: Int) -> String {
        let where_ =
            apiLevel >= 30
            ? "Settings › Security › Encryption & credentials › Install a certificate › CA certificate"
            : "Settings › Security › Encryption & credentials › Install from storage"
        return "On the emulator, open \(where_), pick Tether-CA.crt in Downloads and confirm (Android may ask for a screen lock first); this system image does not let Tether trust its certificate itself, and only apps that trust user certificates, such as Chrome, are read then."
    }

    /// The certificate's file name in Android's system store: OpenSSL's old subject hash (the
    /// first four bytes of the MD5 of the DER subject, little-endian) in hex, then ".0".
    static func systemStoreName(pem: String) throws -> String {
        let body = pem.split(whereSeparator: \.isNewline)
            .filter { !$0.hasPrefix("-----") }
            .joined()
        guard let der = Data(base64Encoded: body), let subject = DER.subject(ofCertificate: [UInt8](der)) else {
            throw DeviceError.operationFailed("Tether's certificate is not a PEM certificate it can read.")
        }
        let digest = Array(Insecure.MD5.hash(data: subject))
        let hash = UInt32(digest[0]) | UInt32(digest[1]) << 8 | UInt32(digest[2]) << 16 | UInt32(digest[3]) << 24
        return String(format: "%08x.0", hash)
    }

    // MARK: Helpers

    private func run(_ command: String, operation: String) async throws {
        let result = try await shell(command)
        guard result.succeeded else {
            throw DeviceError.operationFailed("Failed \(operation): \(result.failureMessage)")
        }
    }
}

/// Just enough DER to find a certificate's subject.
enum DER {
    /// The element at `offset`: its tag, where its contents start, and where it ends.
    static func element(_ bytes: [UInt8], at offset: Int) -> (tag: UInt8, contents: Int, end: Int)? {
        guard offset + 1 < bytes.count else { return nil }
        let tag = bytes[offset]
        var index = offset + 1
        let first = bytes[index]
        index += 1
        var length = 0
        if first < 0x80 {
            length = Int(first)
        } else {
            let count = Int(first & 0x7F)
            guard count > 0, count <= 4, index + count <= bytes.count else { return nil }
            for byte in bytes[index..<index + count] { length = length << 8 | Int(byte) }
            index += count
        }
        guard index + length <= bytes.count else { return nil }
        return (tag, index, index + length)
    }

    /// The DER bytes of the certificate's subject name, tag and length included.
    static func subject(ofCertificate bytes: [UInt8]) -> [UInt8]? {
        guard let certificate = element(bytes, at: 0), certificate.tag == 0x30,
            let tbs = element(bytes, at: certificate.contents), tbs.tag == 0x30
        else { return nil }
        var offset = tbs.contents
        var fields: [(tag: UInt8, start: Int, end: Int)] = []
        while offset < tbs.end, fields.count < 7, let field = element(bytes, at: offset) {
            fields.append((field.tag, offset, field.end))
            offset = field.end
        }
        // [0] version (optional), serial, signature algorithm, issuer, validity, subject.
        let skip = fields.first?.tag == 0xA0 ? 1 : 0
        guard fields.count > skip + 4 else { return nil }
        let subject = fields[skip + 4]
        guard subject.tag == 0x30 else { return nil }
        return Array(bytes[subject.start..<subject.end])
    }
}

// MARK: Session

extension AndroidSession: NetworkRoutingSession {
    /// Emulators reach this Mac's loopback at 10.0.2.2; real Android devices tunnel `127.0.0.1`
    /// back over `adb reverse`.
    public var networkProxyHost: String {
        isPhysicalDevice ? "127.0.0.1" : AndroidNetworkRouting.hostAlias
    }

    public var networkProxyPort: UInt16? { isolation.map { UInt16($0.proxyPort) } }

    public var networkCertificateStep: String? { certificateStep.withLock { $0 } }

    /// Emulators route through 10.0.2.2; physical Android devices set up `adb reverse tcp:<port>
    /// tcp:<port>` so the proxy still listens on loopback only. Nil takes the proxy setting (and
    /// any reverse tunnel) off. Works after the session was invalidated too, over a fresh adb
    /// connection, so a capture can always be stopped.
    public func setNetworkRoute(_ route: NetworkRoute?) async throws {
        let routing = networkRouting
        guard let route else {
            try await routing.remove()
            if let reversedPort = takeReversedProxyPort() {
                try? await adb.killReverse(remote: "tcp:\(reversedPort)")
            }
            certificateStep.withLock { $0 = nil }
            return
        }
        if isPhysicalDevice {
            try await adb.reverse(remote: "tcp:\(route.proxyPort)", local: "tcp:\(route.proxyPort)")
            setReversedProxyPort(route.proxyPort)
        }
        do {
            let step = try await routing.apply(route)
            certificateStep.withLock { $0 = step }
        } catch {
            if isPhysicalDevice, let reversedPort = takeReversedProxyPort() {
                try? await adb.killReverse(remote: "tcp:\(reversedPort)")
            }
            throw error
        }
    }

    var networkRouting: AndroidNetworkRouting {
        let adb = adb
        let reconnect = reconnectTransport
        return AndroidNetworkRouting(
            shell: { command in
                if !adb.isClosed {
                    do {
                        return try await adb.shell(command, timeout: .seconds(60))
                    } catch {
                        guard adb.isClosed else { throw error }
                    }
                }
                // The session was invalidated or its connection dropped: use a fresh transport.
                let fresh = try await reconnect()
                defer { fresh.close() }
                return try await fresh.shell(command, timeout: .seconds(60))
            },
            apiLevel: apiLevel)
    }
}
