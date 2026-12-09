import CryptoKit
import Foundation
import Security
import Testing
@testable import TetherRemoteHost

/// The certificate the local network page is served with: what it holds, that the system's own
/// certificate code reads and accepts it, and when it is made again.
struct BrowserCertificateTests {
    private let names = ["test-mac.local", "localhost"]

    private func secCertificate(_ certificate: BrowserCertificate) throws -> SecCertificate {
        try #require(SecCertificateCreateWithData(nil, certificate.der as CFData))
    }

    /// The DNS names in a certificate's subject alternative names, as the system reads them.
    private func alternativeNames(_ certificate: SecCertificate) throws -> [String] {
        let keys = [kSecOIDSubjectAltName] as CFArray
        let values = try #require(SecCertificateCopyValues(certificate, keys, nil) as? [String: Any])
        let property = try #require(values[kSecOIDSubjectAltName as String] as? [String: Any])
        let entries = try #require(property[kSecPropertyKeyValue as String] as? [[String: Any]])
        // The entries also say whether the extension is critical.
        return entries.filter { $0[kSecPropertyKeyLabel as String] as? String == "DNS Name" }
            .compactMap { $0[kSecPropertyKeyValue as String] as? String }
    }

    /// Whether the system's TLS server policy accepts `certificate` for `host`, trusting only it.
    private func trusted(_ certificate: SecCertificate, for host: String, at date: Date = Date()) throws -> Bool {
        var trust: SecTrust?
        let status = SecTrustCreateWithCertificates(certificate, SecPolicyCreateSSL(true, host as CFString), &trust)
        let made = try #require(trust)
        #expect(status == errSecSuccess)
        SecTrustSetAnchorCertificates(made, [certificate] as CFArray)
        SecTrustSetAnchorCertificatesOnly(made, true)
        SecTrustSetVerifyDate(made, date as CFDate)
        return SecTrustEvaluateWithError(made, nil)
    }

    @Test func theSystemReadsItAndAcceptsItForItsNames() throws {
        let certificate = try BrowserCertificate.issue(privateKey: P256.Signing.PrivateKey(), dnsNames: names, commonName: "Tether Test")
        let parsed = try secCertificate(certificate)
        #expect(try alternativeNames(parsed) == names)
        #expect(SecCertificateCopySubjectSummary(parsed) as String? == "Tether Test")
        let publicKey = try #require(SecCertificateCopyKey(parsed))
        #expect(SecKeyCopyExternalRepresentation(publicKey, nil) as Data? == certificate.privateKey.publicKey.x963Representation)

        // A TLS server certificate for exactly its names, valid now and for a little over a year.
        #expect(try trusted(parsed, for: "test-mac.local"))
        #expect(try trusted(parsed, for: "localhost"))
        #expect(try !trusted(parsed, for: "other-mac.local"))
        #expect(try trusted(parsed, for: "localhost", at: Date().addingTimeInterval(390 * 86_400)))
        #expect(try !trusted(parsed, for: "localhost", at: Date().addingTimeInterval(400 * 86_400)))
        #expect(try !trusted(parsed, for: "localhost", at: Date().addingTimeInterval(-2 * 86_400)))
    }

    @Test func itsIdentityIsMadeInMemory() throws {
        let certificate = try BrowserCertificate.issue(privateKey: P256.Signing.PrivateKey(), dnsNames: names, commonName: "Tether Test")
        let identity = try certificate.identity()
        var copied: SecCertificate?
        #expect(SecIdentityCopyCertificate(identity, &copied) == errSecSuccess)
        #expect(copied.map { SecCertificateCopyData($0) as Data } == certificate.der)
        #expect(sec_identity_create(identity) != nil)
    }

    @Test func theFingerprintIsTheSHA256OfTheCertificateAsBrowsersShowIt() throws {
        let certificate = try BrowserCertificate.issue(privateKey: P256.Signing.PrivateKey(), dnsNames: names, commonName: "Tether Test")
        let pairs = certificate.fingerprint.split(separator: " ")
        #expect(pairs.count == 32)
        #expect(pairs.allSatisfy { $0.count == 2 && $0.allSatisfy { "0123456789ABCDEF".contains($0) } })
        #expect(certificate.sha256 == Data(SHA256.hash(data: certificate.der)))
        #expect(BrowserCertificate.formatFingerprint(Data([0x0A, 0xFF, 0x00])) == "0A FF 00")
    }

    @Test func aStoreKeepsOneCertificateAcrossLoads() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "BrowserCertificateTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        for store in [MemorySecureStore(), FileSecureStore(directory: folder)] as [any RemoteSecureStore] {
            let first = try BrowserCertificateStore(store: store, commonName: "Tether Test").certificate(for: names)
            let again = try BrowserCertificateStore(store: store, commonName: "Tether Test").certificate(for: names)
            #expect(again == first)
            #expect(again.fingerprint == first.fingerprint)
        }
        // The file store keeps it readable by the user only.
        let file = folder.appending(path: BrowserCertificateStore.account)
        let permissions = try FileManager.default.attributesOfItem(atPath: file.path(percentEncoded: false))[.posixPermissions] as? Int
        #expect(permissions == 0o600)
    }

    @Test func aNewNameOrANearEndMakesANewCertificateWithTheSameKey() throws {
        let store = BrowserCertificateStore(store: MemorySecureStore(), commonName: "Tether Test")
        let now = Date()
        let first = try store.certificate(for: names, now: now)

        let renamed = try store.certificate(for: ["renamed-mac.local", "localhost"], now: now)
        #expect(renamed.fingerprint != first.fingerprint)
        #expect(renamed.privateKey.rawRepresentation == first.privateKey.rawRepresentation)
        #expect(try alternativeNames(secCertificate(renamed)) == ["renamed-mac.local", "localhost"])
        // And it is the one kept from then on.
        #expect(try store.certificate(for: ["renamed-mac.local", "localhost"], now: now) == renamed)

        let later = now.addingTimeInterval(BrowserCertificate.lifetime - BrowserCertificate.renewalMargin)
        let renewed = try store.certificate(for: ["renamed-mac.local", "localhost"], now: later)
        #expect(renewed.fingerprint != renamed.fingerprint)
        #expect(renewed.privateKey.rawRepresentation == first.privateKey.rawRepresentation)
        #expect(renewed.notAfter > renamed.notAfter)
    }

    @Test func aDamagedRecordIsReplaced() throws {
        let memory = MemorySecureStore()
        try memory.set(Data("not json".utf8), for: BrowserCertificateStore.account)
        let store = BrowserCertificateStore(store: memory, commonName: "Tether Test")
        let made = try store.certificate(for: names)
        #expect(try store.certificate(for: names) == made)
        #expect(throws: (any Error).self) {
            try BrowserCertificate.issue(privateKey: P256.Signing.PrivateKey(), dnsNames: [], commonName: "Tether Test")
        }
    }

    @Test func derIsWrittenAsTheStandardSays() {
        #expect(DER.oid("1.2.840.10045.4.3.2") == Data([0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]))
        #expect(DER.length(0x7F) == Data([0x7F]))
        #expect(DER.length(0x80) == Data([0x81, 0x80]))
        #expect(DER.length(70_000) == Data([0x83, 0x01, 0x11, 0x70]))
        #expect(DER.integer(Data([0x00, 0x00, 0x05])) == Data([0x02, 0x01, 0x05]))
        #expect(DER.integer(Data([0x80])) == Data([0x02, 0x02, 0x00, 0x80]))
        #expect(DER.integer(Data()) == Data([0x02, 0x01, 0x00]))
        let utc = Date(timeIntervalSince1970: 1_767_225_600)  // 2026-01-01 00:00:00 UTC
        #expect(DER.time(utc) == Data([0x17, 0x0D]) + Data("260101000000Z".utf8))
        let generalized = Date(timeIntervalSince1970: 2_524_608_000)  // 2050-01-01 00:00:00 UTC
        #expect(DER.time(generalized) == Data([0x18, 0x0F]) + Data("20500101000000Z".utf8))
    }
}
