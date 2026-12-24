import CryptoKit
import Foundation
import LocalAuthentication
import OSLog
import Security
import TetherCore

/// The passcodes a person had Tether remember in the Unlock keypad: each behind Touch ID, or in
/// the Keychain alone when they chose to use it without Touch ID. Separate from Automation. Each
/// local host uses its own Keychain service.
public actor MirrorPasscode {
    public static let shared = MirrorPasscode()
    private typealias Key = SecureEnclave.P256.KeyAgreement.PrivateKey
    private static let logger = Logger(subsystem: "dev.tether.physical", category: "Passcode")
    private let service: String
    /// The passcodes kept without Touch ID.
    private let plain: any PasscodeStore

    public init(standaloneProfile: String? = nil) {
        self.init(standaloneProfile: standaloneProfile, plain: nil)
    }

    /// With another place for the passcodes kept without Touch ID, for tests.
    init(standaloneProfile: String?, plain: (any PasscodeStore)?) {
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
        self.plain = plain ?? KeychainPasscodeStore(service: service + ".without-touch-id")
    }

    public enum Failure: LocalizedError, Equatable {
        case unavailable, cancelled, lockedOut, invalid, keychain

        public var errorDescription: String? {
            switch self {
            case .unavailable: "Touch ID isn’t available on this Mac right now."
            case .cancelled: "Touch ID was cancelled."
            case .lockedOut: "Touch ID is off after too many attempts. Lock this Mac and unlock it with its password."
            case .invalid: "The saved passcode can’t be opened any more. Forget it, then save it again."
            case .keychain: "The Keychain didn’t answer the request."
            }
        }
    }

    public enum Status: Sendable { case missing, saved, savedWithoutTouchID, unavailable }

    /// Whether this Mac can keep a passcode behind Touch ID now.
    public static var isTouchIDAvailable: Bool {
        SecureEnclave.isAvailable
            && LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    private func item(_ id: DeviceID) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: id.rawValue,
         kSecAttrSynchronizable as String: false]
    }

    public func status(_ id: DeviceID) -> Status {
        let status = SecItemCopyMatching(item(id) as CFDictionary, nil)
        if status == errSecSuccess { return .saved }
        guard status == errSecItemNotFound, let others = try? plain.saved() else { return .unavailable }
        return others.contains { $0.deviceID == id } ? .savedWithoutTouchID : .missing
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
        do {
            guard try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
            else { throw Failure.unavailable }
        } catch let error as LAError {
            Self.logger.error("Touch ID failed: \(error.code.rawValue, privacy: .public)")
            throw Self.failure(for: error.code)
        }
        try Task.checkCancellation()
        return context
    }

    static func failure(for code: LAError.Code) -> Failure {
        switch code {
        case .userCancel, .appCancel, .systemCancel, .userFallback, .authenticationFailed: .cancelled
        case .biometryLockout: .lockedOut
        default: .unavailable
        }
    }

    public func save(_ value: Passcode, for id: DeviceID, name: String, requiringTouchID: Bool) throws {
        guard value.isNumeric, value.withText({ [4, 6].contains($0.count) }) else { throw Failure.invalid }
        guard requiringTouchID else {
            try Task.checkCancellation()
            do { try plain.save(value, for: id, deviceName: name) } catch { throw Failure.keychain }
            return
        }
        guard Self.isTouchIDAvailable else { throw Failure.unavailable }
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

    /// Asks for Touch ID, unless the person chose to use this passcode without it.
    public func load(_ id: DeviceID, name: String) async throws -> Passcode {
        if status(id) == .savedWithoutTouchID {
            guard let code = try? plain.passcode(for: id) else { throw Failure.keychain }
            guard code.isNumeric else { throw Failure.invalid }
            return code
        }
        // Look up the record after authentication so Forget during the prompt takes effect.
        let context = try await authorize("Unlock \(name) with its saved passcode.")
        defer { context.invalidate() }
        var query = item(id)
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { throw Failure.keychain }
        do {
            let record = try JSONDecoder().decode(Record.self, from: data)
            let key = try Key(dataRepresentation: record.wrappedKey, authenticationContext: context)
            return try record.open(using: key, info: info(id))
        } catch {
            let reason = error as NSError
            Self.logger.error("The saved passcode could not be opened: \(reason.domain, privacy: .public) \(reason.code, privacy: .public)")
            throw Failure.invalid
        }
    }

    public func forget(_ id: DeviceID) throws {
        let status = SecItemDelete(item(id) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain }
        do { try plain.remove(id) } catch { throw Failure.keychain }
    }
}
