import Foundation
import Security
import TetherCore

/// The RSA key an adb client signs in to a device with: this Mac's (`~/.android/adbkey`), or the
/// one made for a single emulator of a worker (`WorkerAdbKey`).
///
/// The emulator passes the matching public key to the device at boot, so a connection signed with
/// it is accepted without a prompt on the device. Tether only reads this Mac's key; when there is
/// none, the emulator creates one the first time it starts.
struct AdbKey: @unchecked Sendable {
    let privateKey: SecKey
    /// The file it was read from.
    var file: URL?

    /// Where adb keeps its key: `ANDROID_USER_HOME`, then `ANDROID_SDK_HOME/.android`, then
    /// `~/.android`.
    static func defaultURL(environment: [String: String] = ProcessInfo.processInfo.environment) -> URL {
        if let home = environment["ANDROID_USER_HOME"], !home.isEmpty {
            return URL(filePath: home, directoryHint: .isDirectory).appending(path: "adbkey")
        }
        if let home = environment["ANDROID_SDK_HOME"], !home.isEmpty {
            return URL(filePath: home, directoryHint: .isDirectory).appending(path: ".android/adbkey")
        }
        return URL.homeDirectory.appending(path: ".android/adbkey")
    }

    static func load(from url: URL = defaultURL()) throws -> AdbKey {
        guard let pem = try? String(contentsOf: url, encoding: .utf8) else {
            throw DeviceError.backendUnavailable(
                "There is no adb key at \(url.path(percentEncoded: false)). Start any emulator once (it creates the key), then try again.")
        }
        var key = try AdbKey(pem: pem)
        key.file = url
        return key
    }

    /// The key to sign in to the emulator named `emulator` with. There is none for a worker's
    /// emulator that does not run.
    static func load(emulator: String) throws -> AdbKey {
        guard DedicatedEmulator.isWorkerName(emulator) else { return try load() }
        return try load(from: WorkerAdbKey.file(emulator: emulator))
    }

    init(pem: String) throws {
        let body = pem.split(separator: "\n")
            .filter { !$0.hasPrefix("-----") }
            .joined()
        guard let der = Data(base64Encoded: body) else {
            throw DeviceError.operationFailed("The adb key is not valid PEM.")
        }
        let pkcs1 = pem.contains("BEGIN RSA PRIVATE KEY") ? der : try Self.rsaKey(fromPKCS8: der)
        var error: Unmanaged<CFError>?
        let attributes: [CFString: Any] = [
            kSecAttrKeyType: kSecAttrKeyTypeRSA,
            kSecAttrKeyClass: kSecAttrKeyClassPrivate,
        ]
        guard let key = SecKeyCreateWithData(pkcs1 as CFData, attributes as CFDictionary, &error) else {
            let reason = error?.takeRetainedValue().localizedDescription ?? "unknown error"
            throw DeviceError.operationFailed("The adb key could not be read: \(reason)")
        }
        privateKey = key
    }

    /// Signs an adb AUTH token. adbd checks it with `RSA_verify(NID_sha1, token, …)`: the token
    /// stands in for a SHA-1 digest, so it is signed as one, with PKCS #1 v1.5 padding.
    func sign(token: Data) throws -> Data {
        var error: Unmanaged<CFError>?
        guard
            let signature = SecKeyCreateSignature(
                privateKey, .rsaSignatureDigestPKCS1v15SHA1, token as CFData, &error)
        else {
            let reason = error?.takeRetainedValue().localizedDescription ?? "unknown error"
            throw DeviceError.operationFailed("Could not sign in to the emulator's adb: \(reason)")
        }
        return signature as Data
    }

    /// The RSAPrivateKey inside a PKCS #8 PrivateKeyInfo:
    /// SEQUENCE { INTEGER version, SEQUENCE { OID, NULL }, OCTET STRING { RSAPrivateKey } }.
    static func rsaKey(fromPKCS8 der: Data) throws -> Data {
        var reader = DERReader(der)
        var info = try reader.enter(tag: 0x30)
        _ = try info.element(tag: 0x02)
        _ = try info.element(tag: 0x30)
        return try info.element(tag: 0x04)
    }
}

/// Just enough DER to unwrap a PKCS #8 key.
struct DERReader {
    private let data: [UInt8]
    private var offset = 0

    init(_ data: Data) { self.data = Array(data) }

    mutating func enter(tag: UInt8) throws -> DERReader {
        DERReader(Data(try element(tag: tag)))
    }

    mutating func element(tag: UInt8) throws -> Data {
        guard offset < data.count, data[offset] == tag else { throw DeviceError.operationFailed("The adb key is not a PKCS #8 RSA key.") }
        offset += 1
        guard offset < data.count else { throw DeviceError.operationFailed("The adb key is truncated.") }
        var length = Int(data[offset])
        offset += 1
        if length & 0x80 != 0 {
            let count = length & 0x7F
            guard count <= 4, offset + count <= data.count else { throw DeviceError.operationFailed("The adb key is truncated.") }
            length = data[offset..<offset + count].reduce(0) { $0 << 8 | Int($1) }
            offset += count
        }
        guard offset + length <= data.count else { throw DeviceError.operationFailed("The adb key is truncated.") }
        defer { offset += length }
        return Data(data[offset..<offset + length])
    }
}
