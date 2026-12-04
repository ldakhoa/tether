import Foundation
import Security

/// Saved passcodes as generic passwords in the Keychain: one item per device, its account the
/// device's ID, its comment the device's name. Every query names `service`, so only Tether's own
/// items are ever read, changed or removed.
public struct KeychainPasscodeStore: PasscodeStore {
    /// The running build's service (`dev.tether.Tether.device-passcodes` for the release). Tests
    /// pass one of their own and remove it at the end.
    public static var appService: String { Tether.identity.passcodeKeychainService }

    public let service: String

    public init(service: String = KeychainPasscodeStore.appService) {
        self.service = service
    }

    public func saved() throws -> [SavedPasscode] {
        var query = base
        query[kSecMatchLimit as String] = kSecMatchLimitAll
        query[kSecReturnAttributes as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return [] }
        guard status == errSecSuccess else { throw PasscodeStoreError(action: "read the saved passcodes", status: status) }
        let items = result as? [[String: Any]] ?? []
        return items.compactMap { item -> SavedPasscode? in
            guard let account = item[kSecAttrAccount as String] as? String else { return nil }
            let name = item[kSecAttrComment as String] as? String ?? account
            return SavedPasscode(deviceID: DeviceID(account), deviceName: name)
        }
        .sorted { $0.deviceName.localizedStandardCompare($1.deviceName) == .orderedAscending }
    }

    public func passcode(for deviceID: DeviceID) throws -> Passcode? {
        var query = item(deviceID)
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw PasscodeStoreError(action: "read the saved passcode", status: status) }
        return (result as? Data).flatMap { String(data: $0, encoding: .utf8) }.flatMap(Passcode.init)
    }

    public func save(_ passcode: Passcode, for deviceID: DeviceID, deviceName: String) throws {
        let data = passcode.withText { Data($0.utf8) }
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrComment as String: deviceName,
            kSecAttrLabel as String: "Tether: passcode for \(deviceName)",
        ]
        var status = SecItemUpdate(item(deviceID) as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            var add = item(deviceID)
            add.merge(attributes) { $1 }
            // Readable only while this Mac is unlocked, and never synced to other Macs.
            add[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            add[kSecAttrSynchronizable as String] = false
            status = SecItemAdd(add as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw PasscodeStoreError(action: "save the passcode", status: status) }
    }

    public func remove(_ deviceID: DeviceID) throws {
        let status = SecItemDelete(item(deviceID) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw PasscodeStoreError(action: "remove the passcode", status: status)
        }
    }

    /// Removes every item of `service`. For tests that use a service of their own.
    public func removeAll() throws {
        let status = SecItemDelete(base as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw PasscodeStoreError(action: "remove the passcodes", status: status)
        }
    }

    private var base: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service]
    }

    private func item(_ deviceID: DeviceID) -> [String: Any] {
        var query = base
        query[kSecAttrAccount as String] = deviceID.rawValue
        return query
    }
}

/// A Keychain call failed. Says what failed and the status, never a passcode.
public struct PasscodeStoreError: LocalizedError, Sendable, Equatable {
    public var action: String
    public var status: OSStatus

    public init(action: String, status: OSStatus) {
        self.action = action
        self.status = status
    }

    public var errorDescription: String? {
        let reason = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
        return "Tether couldn’t \(action) in the Keychain: \(reason)."
    }
}
