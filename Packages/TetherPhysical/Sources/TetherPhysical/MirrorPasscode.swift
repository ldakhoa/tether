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
    /// The devices whose saved passcode was sent and did not visibly unlock them.
    private var doubtful: Set<DeviceID> = []
    /// How many are sending each device's saved passcode now.
    private var tries: [DeviceID: Int] = [:]
    private var onDoubtful: (@Sendable (DeviceID) -> Void)?
    private var onForgotten: (@Sendable (DeviceID) -> Void)?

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
        case unavailable, cancelled, lockedOut, invalid, keychain, needsPermission

        public var errorDescription: String? {
            switch self {
            case .unavailable: "Touch ID isn’t available on this Mac right now."
            case .cancelled: "Touch ID was cancelled."
            case .lockedOut: "Touch ID is off after too many attempts. Lock this Mac and unlock it with its password."
            case .invalid: "The saved passcode can’t be opened any more. Forget it, then save it again."
            case .keychain: "The Keychain didn’t answer the request."
            case .needsPermission: "The passcode is saved without Touch ID, and this request may not use it."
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
        // Invalidating a context while it waits for a fingerprint is what `invalidate` is for.
        nonisolated(unsafe) let context = LAContext()
        context.localizedFallbackTitle = ""
        do {
            // Whoever asked is gone: the prompt goes too, so that no later touch answers it.
            let isTheirs = try await withTaskCancellationHandler {
                try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
            } onCancel: {
                context.invalidate()
            }
            guard isTheirs else { throw Failure.unavailable }
        } catch let error as LAError {
            try Task.checkCancellation()
            Self.logger.error("Touch ID failed: \(error.code.rawValue, privacy: .public)")
            throw Self.failure(for: error.code)
        }
        try Task.checkCancellation()
        return context
    }

    /// What the Touch ID prompt says. The client chose its own name, so only a short line of it shows.
    static func reason(name: String, client: String?) -> String {
        let shown = String((client ?? "").filter { !$0.isNewline }.prefix(40)).trimmingCharacters(in: .whitespaces)
        return "Unlock \(name) with its saved passcode\(shown.isEmpty ? "" : ", asked for by “\(shown)”")."
    }

    static func failure(for code: LAError.Code) -> Failure {
        switch code {
        case .userCancel, .appCancel, .systemCancel, .userFallback, .authenticationFailed: .cancelled
        case .biometryLockout: .lockedOut
        default: .unavailable
        }
    }

    /// Keeps the passcode in place of the one saved before, in whichever way that was kept. Until the
    /// new one is saved the old one stays.
    public func save(_ value: Passcode, for id: DeviceID, name: String, requiringTouchID: Bool) throws {
        guard value.isNumeric, value.withText({ [4, 6].contains($0.count) }) else { throw Failure.invalid }
        guard requiringTouchID else {
            try Task.checkCancellation()
            let isAnother = (try? plain.passcode(for: id)) != value
            do { try plain.save(value, for: id, deviceName: name) } catch { throw Failure.keychain }
            // The one behind Touch ID would be used before this one.
            let status = SecItemDelete(item(id) as CFDictionary)
            guard status == errSecSuccess || status == errSecItemNotFound else {
                try? plain.remove(id)
                throw Failure.keychain
            }
            doubtful.remove(id)
            if isAnother { onForgotten?(id) }
            return
        }
        guard Self.isTouchIDAvailable else { throw Failure.unavailable }
        guard let acl = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                                                       [.privateKeyUsage, .biometryCurrentSet], nil)
        else { throw Failure.unavailable }
        try Task.checkCancellation()
        let key = try Key(accessControl: acl)
        let record = try Record(value, key: key.publicKey, wrappedKey: key.dataRepresentation, info: info(id))
        let data = [kSecValueData as String: try JSONEncoder().encode(record)] as [String: Any]
        try Task.checkCancellation()
        var status = SecItemUpdate(item(id) as CFDictionary, data as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(item(id).merging(data) { $1 } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw Failure.keychain }
        doubtful.remove(id)
        // Behind Touch ID means that no copy opens without it.
        do { try plain.remove(id) } catch { throw Failure.keychain }
    }

    /// Asks for Touch ID, unless the person chose to use this passcode without it.
    ///
    /// - Parameters:
    ///   - client: Who asks, when it is not the person at this Mac. The prompt names it.
    ///   - allowingWithoutTouchID: Whether they may use a passcode that needs no fingerprint.
    public func load(
        _ id: DeviceID, name: String, client: String? = nil, allowingWithoutTouchID: Bool = true
    ) async throws -> Passcode {
        if status(id) == .savedWithoutTouchID {
            guard allowingWithoutTouchID else { throw Failure.needsPermission }
            guard let code = try? plain.passcode(for: id) else { throw Failure.keychain }
            guard code.isNumeric else { throw Failure.invalid }
            return code
        }
        // Look up the record after authentication so Forget during the prompt takes effect.
        let context = try await authorize(Self.reason(name: name, client: client))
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
        doubtful.remove(id)
        onForgotten?(id)
    }

    /// Called after a device's passcode was forgotten here, also because another one that opens
    /// without Touch ID took its place.
    public func setOnForgotten(_ handler: (@Sendable (DeviceID) -> Void)?) { onForgotten = handler }

    // MARK: A passcode that may be wrong

    /// How sending the saved passcode went.
    public enum TryResult: Sendable {
        /// The device got nothing of it.
        case notSent
        case unlocked
        /// It was sent, and the device did not visibly unlock.
        case unconfirmed
    }

    /// Whether the saved passcode was sent and did not visibly unlock the device, or is being sent.
    /// Sending a wrong one again makes the device refuse passcodes for longer and longer, so nobody
    /// but the person at this Mac may until it is saved anew, forgotten or seen to work.
    func isDoubtful(_ id: DeviceID) -> Bool { doubtful.contains(id) || tries[id] != nil }

    /// Call right before sending the saved passcode, and `endTry` afterwards. False when it is
    /// doubtful and may not be sent, which never holds back the person at this Mac.
    public func beginTry(_ id: DeviceID, isPersonAsking: Bool) -> Bool {
        guard isPersonAsking || !isDoubtful(id) else { return false }
        tries[id, default: 0] += 1
        return true
    }

    public func endTry(_ id: DeviceID, _ result: TryResult) {
        if let count = tries[id] { tries[id] = count > 1 ? count - 1 : nil }
        switch result {
        case .notSent: break
        case .unlocked: trust(id)
        case .unconfirmed:
            doubtful.insert(id)
            onDoubtful?(id)
        }
    }

    /// Called when a saved passcode was sent and did not visibly unlock its device: another copy of
    /// it, kept elsewhere on this Mac, is probably wrong too.
    public func setOnDoubtful(_ handler: (@Sendable (DeviceID) -> Void)?) { onDoubtful = handler }

    /// Another copy of the device's passcode did not work: the one kept here is not sent again until
    /// the person at this Mac asks for it, or it is saved anew.
    public func distrust(_ id: DeviceID) {
        guard [.saved, .savedWithoutTouchID].contains(status(id)) else { return }
        doubtful.insert(id)
    }

    /// The saved passcode was seen to work after all.
    public func trust(_ id: DeviceID) { doubtful.remove(id) }
}
