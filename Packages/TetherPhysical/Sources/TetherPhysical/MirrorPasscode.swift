import CryptoKit
import Foundation
import LocalAuthentication
import Security
import TetherCore

/// Separate from Automation. Each local host uses its own Keychain service.
public actor MirrorPasscode {
    public static let shared = MirrorPasscode()
    private typealias Key = SecureEnclave.P256.KeyAgreement.PrivateKey
    private let service: String

    public init(standaloneProfile: String? = nil) {
        let base = Tether.identity.passcodeKeychainService
        if let standaloneProfile {
            #if DEBUG
            service = base + ".standalone.debug." + standaloneProfile
            #else
            service = base + ".standalone." + standaloneProfile
            #endif
        } else {
            service = base + ".mirror"
        }
    }

    enum Failure: Error { case unavailable, invalid, keychain }

    public enum Status: Sendable { case missing, saved, unavailable }

    private func item(_ id: DeviceID) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: id.rawValue,
         kSecAttrSynchronizable as String: false]
    }

    public func status(_ id: DeviceID) -> Status {
        let status = SecItemCopyMatching(item(id) as CFDictionary, nil)
        if status == errSecSuccess { return .saved }
        guard status == errSecItemNotFound, SecureEnclave.isAvailable,
              LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        else { return .unavailable }
        return .missing
    }

    // The login Keychain holds only ciphertext and an opaque, Mac-bound key representation.
    // The Secure Enclave enforces the current biometric enrollment on private key use.
    struct Record: Codable {
        let wrappedKey: Data
        let encapsulatedKey: Data
        let ciphertext: Data

        init(_ value: Passcode, key: P256.KeyAgreement.PublicKey, wrappedKey: Data, info: Data) throws {
            var sender = try HPKE.Sender(recipientKey: key, ciphersuite: .P256_SHA256_AES_GCM_256, info: info)
            self.wrappedKey = wrappedKey
            encapsulatedKey = sender.encapsulatedKey
            ciphertext = try value.withText { try sender.seal(Data($0.utf8)) }
        }

        func open<Key: HPKEDiffieHellmanPrivateKey>(using key: Key, info: Data) throws -> Passcode {
            var recipient = try HPKE.Recipient(privateKey: key, ciphersuite: .P256_SHA256_AES_GCM_256,
                                               info: info, encapsulatedKey: encapsulatedKey)
            let bytes = try recipient.open(ciphertext)
            guard let code = Passcode(String(decoding: bytes, as: UTF8.self)), code.isNumeric else { throw Failure.invalid }
            return code
        }
    }

    private func info(_ id: DeviceID) -> Data { Data((service + "/" + id.rawValue).utf8) }

    private func authorize(_ reason: String) async throws -> LAContext {
        try Task.checkCancellation()
        let context = LAContext()
        context.localizedFallbackTitle = ""
        guard try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
        else { throw Failure.unavailable }
        try Task.checkCancellation()
        return context
    }

    public func save(_ value: Passcode, for id: DeviceID) throws {
        guard value.isNumeric, value.withText({ [4, 6].contains($0.count) }),
              LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        else { throw Failure.unavailable }
        guard let acl = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                                                       [.privateKeyUsage, .biometryCurrentSet], nil)
        else { throw Failure.unavailable }
        try Task.checkCancellation()
        let key = try Key(accessControl: acl)
        let record = try Record(value, key: key.publicKey, wrappedKey: key.dataRepresentation, info: info(id))
        var add = item(id)
        add[kSecValueData as String] = try JSONEncoder().encode(record)
        try Task.checkCancellation()
        guard SecItemAdd(add as CFDictionary, nil) == errSecSuccess else { throw Failure.keychain }
    }

    public func load(_ id: DeviceID, name: String) async throws -> Passcode {
        // Look up the record after authentication so Forget during the prompt takes effect.
        let context = try await authorize("Unlock \(name) with its saved passcode.")
        defer { context.invalidate() }
        var query = item(id)
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { throw Failure.keychain }
        let record = try JSONDecoder().decode(Record.self, from: data)
        let key = try Key(dataRepresentation: record.wrappedKey, authenticationContext: context)
        return try record.open(using: key, info: info(id))
    }

    public func forget(_ id: DeviceID) throws {
        let status = SecItemDelete(item(id) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain }
    }
}
