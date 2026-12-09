#if os(macOS)
import CryptoKit
import Foundation
import Security
import TetherRemoteKit

/// The certificate the Mac serves the browser page with on the local network: self-signed, made
/// by Tether for itself, with an ECDSA P-256 key.
///
/// No browser trusts it, so the first visit shows a warning; the person compares the SHA-256
/// fingerprint on that page with the one Tether shows in Settings before going on. What the
/// certificate buys is a secure context (browsers decode video only on secure pages) and a
/// connection nobody on the network can read or change once the fingerprint was checked.
///
/// It names the Mac's local host name (`name.local`) and `localhost`, is valid for 397 days (the
/// longest browsers accept for a server certificate) and is made again, with the same key, when
/// the name changes or it nears its end. The DER is written here and signed with CryptoKit: a
/// certificate this simple does not justify a dependency.
struct BrowserCertificate: Sendable, Equatable {
    /// How long a new certificate is valid, counting from a day before it was made.
    static let lifetime: TimeInterval = 397 * 86_400
    /// A certificate with less time than this left is made again.
    static let renewalMargin: TimeInterval = 30 * 86_400

    /// The certificate, DER-encoded.
    let der: Data
    let privateKey: P256.Signing.PrivateKey
    /// The DNS names in its subject alternative names, in order.
    let dnsNames: [String]
    let notAfter: Date

    static func == (lhs: BrowserCertificate, rhs: BrowserCertificate) -> Bool {
        lhs.der == rhs.der && lhs.privateKey.rawRepresentation == rhs.privateKey.rawRepresentation
    }

    /// The SHA-256 digest of the DER, which browsers show as the certificate's fingerprint.
    var sha256: Data { Data(SHA256.hash(data: der)) }

    /// `sha256` as browsers show it: upper-case hex in pairs separated by spaces.
    var fingerprint: String { Self.formatFingerprint(sha256) }

    static func formatFingerprint(_ digest: Data) -> String {
        digest.map { String(format: "%02X", $0) }.joined(separator: " ")
    }

    struct Failure: Error, LocalizedError, Equatable {
        let message: String
        var errorDescription: String? { message }
    }

    /// Makes and signs a certificate for `dnsNames` (at least one) with `privateKey`.
    static func issue(
        privateKey: P256.Signing.PrivateKey, dnsNames: [String], commonName: String, now: Date = Date()
    ) throws -> BrowserCertificate {
        guard !dnsNames.isEmpty else { throw Failure(message: "A certificate needs at least one name.") }
        let notBefore = now.addingTimeInterval(-86_400)
        let notAfter = notBefore.addingTimeInterval(lifetime)

        // A random positive serial, so a browser that remembers an earlier certificate of this Mac
        // never sees two with the same issuer and serial.
        var serial = (0..<16).map { _ in UInt8.random(in: 0...255) }
        serial[0] = (serial[0] & 0x3F) | 0x40

        let ecdsaWithSHA256 = DER.sequence(DER.oid("1.2.840.10045.4.3.2"))
        let name = DER.sequence(DER.set(DER.sequence(DER.oid("2.5.4.3"), DER.utf8String(commonName))))
        let alternativeNames = DER.sequence(dnsNames.map { DER.contextPrimitive(2, Data($0.utf8)) })
        let extensions = DER.sequence(
            // Basic constraints: not a certificate authority.
            DER.sequence(DER.oid("2.5.29.19"), DER.boolean(true), DER.octetString(DER.sequence())),
            // Key usage: digital signature only.
            DER.sequence(DER.oid("2.5.29.15"), DER.boolean(true), DER.octetString(DER.bitString(Data([0x80]), unusedBits: 7))),
            // Extended key usage: TLS server.
            DER.sequence(DER.oid("2.5.29.37"), DER.octetString(DER.sequence(DER.oid("1.3.6.1.5.5.7.3.1")))),
            DER.sequence(DER.oid("2.5.29.17"), DER.octetString(alternativeNames))
        )
        let tbs = DER.sequence(
            DER.contextConstructed(0, DER.integer(Data([2]))),
            DER.integer(Data(serial)),
            ecdsaWithSHA256,
            name,
            DER.sequence(DER.time(notBefore), DER.time(notAfter)),
            name,
            privateKey.publicKey.derRepresentation,
            DER.contextConstructed(3, extensions)
        )
        let signature = try privateKey.signature(for: tbs).derRepresentation
        let der = DER.sequence(tbs, ecdsaWithSHA256, DER.bitString(signature))
        return BrowserCertificate(der: der, privateKey: privateKey, dnsNames: dnsNames, notAfter: notAfter)
    }

    /// The certificate and its key as Security objects, for a TLS listener. Made in memory: no
    /// Keychain item is written or read.
    func identity() throws -> SecIdentity {
        guard let certificate = SecCertificateCreateWithData(nil, der as CFData) else {
            throw Failure(message: "The certificate could not be read.")
        }
        let attributes: [CFString: Any] = [
            kSecAttrKeyType: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeyClass: kSecAttrKeyClassPrivate,
            kSecAttrKeySizeInBits: 256,
        ]
        var error: Unmanaged<CFError>?
        guard let key = SecKeyCreateWithData(privateKey.x963Representation as CFData, attributes as CFDictionary, &error) else {
            let reason = error?.takeRetainedValue().localizedDescription ?? "unknown error"
            throw Failure(message: "The certificate's key could not be read: \(reason)")
        }
        guard let identity = SecIdentityCreate(nil, certificate, key) else {
            throw Failure(message: "The certificate does not match its key.")
        }
        return identity
    }
}

/// Keeps the browser certificate and its key in a `RemoteSecureStore` (the Keychain in the app,
/// under the build's remote control service; files or memory for the command-line host and
/// tests), and makes a new one when there is none or the one kept no longer fits.
struct BrowserCertificateStore: Sendable {
    /// The store's account for the certificate.
    static let account = "browser-certificate"

    let store: any RemoteSecureStore
    /// The certificate's common name, which browsers show on their warning page.
    let commonName: String

    private struct Record: Codable {
        /// `P256.Signing.PrivateKey.rawRepresentation`.
        var privateKey: Data
        var certificate: Data
        var dnsNames: [String]
        var notAfter: Date
    }

    /// The certificate kept for `dnsNames`, or a new one, made with the kept key when there is one
    /// and saved before it is returned. Throws when the store cannot be read or written.
    func certificate(for dnsNames: [String], now: Date = Date()) throws -> BrowserCertificate {
        // A store that cannot be read is an error; a record that does not decode is replaced.
        let record = try store.data(for: Self.account).flatMap { try? JSONDecoder().decode(Record.self, from: $0) }
        let keptKey = record.flatMap { try? P256.Signing.PrivateKey(rawRepresentation: $0.privateKey) }
        if let record, let keptKey, record.dnsNames == dnsNames, record.notAfter.timeIntervalSince(now) > BrowserCertificate.renewalMargin,
           Self.certificate(record.certificate, matches: keptKey)
        {
            return BrowserCertificate(der: record.certificate, privateKey: keptKey, dnsNames: record.dnsNames, notAfter: record.notAfter)
        }
        let issued = try BrowserCertificate.issue(
            privateKey: keptKey ?? P256.Signing.PrivateKey(), dnsNames: dnsNames, commonName: commonName, now: now
        )
        let updated = Record(
            privateKey: issued.privateKey.rawRepresentation, certificate: issued.der, dnsNames: issued.dnsNames, notAfter: issued.notAfter
        )
        try store.setCodable(updated, for: Self.account)
        return issued
    }

    /// Whether `der` parses as a certificate whose public key is `key`'s.
    private static func certificate(_ der: Data, matches key: P256.Signing.PrivateKey) -> Bool {
        guard let certificate = SecCertificateCreateWithData(nil, der as CFData),
              let publicKey = SecCertificateCopyKey(certificate),
              let bytes = SecKeyCopyExternalRepresentation(publicKey, nil) as Data?
        else { return false }
        return bytes == key.publicKey.x963Representation
    }
}

/// Just enough DER to write a certificate.
enum DER {
    static func tlv(_ tag: UInt8, _ content: Data) -> Data {
        var out = Data([tag])
        out.append(length(content.count))
        out.append(content)
        return out
    }

    static func length(_ count: Int) -> Data {
        if count < 0x80 { return Data([UInt8(count)]) }
        var bytes: [UInt8] = []
        var rest = count
        while rest > 0 {
            bytes.insert(UInt8(rest & 0xFF), at: 0)
            rest >>= 8
        }
        return Data([0x80 | UInt8(bytes.count)] + bytes)
    }

    static func sequence(_ items: Data...) -> Data { sequence(items) }
    static func sequence(_ items: [Data]) -> Data { tlv(0x30, items.reduce(Data(), +)) }
    static func set(_ items: Data...) -> Data { tlv(0x31, items.reduce(Data(), +)) }
    static func boolean(_ value: Bool) -> Data { tlv(0x01, Data([value ? 0xFF : 0x00])) }
    static func octetString(_ content: Data) -> Data { tlv(0x04, content) }
    static func utf8String(_ text: String) -> Data { tlv(0x0C, Data(text.utf8)) }

    /// A non-negative integer from its big-endian bytes.
    static func integer(_ bytes: Data) -> Data {
        var content = Data(bytes.drop { $0 == 0 })
        if content.isEmpty || content.first! & 0x80 != 0 { content.insert(0, at: 0) }
        return tlv(0x02, content)
    }

    static func bitString(_ bytes: Data, unusedBits: UInt8 = 0) -> Data {
        tlv(0x03, Data([unusedBits]) + bytes)
    }

    static func oid(_ dotted: String) -> Data {
        let arcs = dotted.split(separator: ".").map { UInt64($0)! }
        var content = Data([UInt8(arcs[0] * 40 + arcs[1])])
        for arc in arcs.dropFirst(2) {
            var chunk = [UInt8(arc & 0x7F)]
            var rest = arc >> 7
            while rest > 0 {
                chunk.insert(UInt8(rest & 0x7F) | 0x80, at: 0)
                rest >>= 7
            }
            content.append(contentsOf: chunk)
        }
        return tlv(0x06, content)
    }

    /// UTCTime through 2049, GeneralizedTime after, as RFC 5280 asks.
    static func time(_ date: Date) -> Data {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: date)
        let year = parts.year!
        let rest = String(format: "%02d%02d%02d%02d%02dZ", parts.month!, parts.day!, parts.hour!, parts.minute!, parts.second!)
        if year < 2050 {
            return tlv(0x17, Data((String(format: "%02d", year % 100) + rest).utf8))
        }
        return tlv(0x18, Data((String(format: "%04d", year) + rest).utf8))
    }

    /// `[number] EXPLICIT`.
    static func contextConstructed(_ number: UInt8, _ content: Data) -> Data { tlv(0xA0 | number, content) }
    /// `[number] IMPLICIT` around a primitive value.
    static func contextPrimitive(_ number: UInt8, _ content: Data) -> Data { tlv(0x80 | number, content) }
}
#endif
