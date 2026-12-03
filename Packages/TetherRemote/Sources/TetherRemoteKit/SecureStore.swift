import Foundation
import Security
import Synchronization

/// Where long-term keys and pairings live. On Apple platforms that is the Keychain.
public protocol RemoteSecureStore: Sendable {
    func data(for account: String) throws -> Data?
    func set(_ data: Data, for account: String) throws
    func remove(_ account: String) throws
}

public struct SecureStoreError: Error, LocalizedError, Equatable {
    public let status: OSStatus
    public let operation: String

    public var errorDescription: String? {
        let message = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
        return "Could not \(operation) the Keychain: \(message)"
    }
}

/// Generic-password items under one service name, readable only on this device after the first
/// unlock.
public struct KeychainSecureStore: RemoteSecureStore {
    public let service: String

    public init(service: String) {
        self.service = service
    }

    private func query(_ account: String) -> [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: account,
        ]
    }

    public func data(for account: String) throws -> Data? {
        var query = query(account)
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        switch status {
        case errSecSuccess: return result as? Data
        case errSecItemNotFound: return nil
        default: throw SecureStoreError(status: status, operation: "read from")
        }
    }

    public func set(_ data: Data, for account: String) throws {
        let update: [CFString: Any] = [kSecValueData: data]
        let status = SecItemUpdate(query(account) as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var item = query(account)
            item[kSecValueData] = data
            item[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            item[kSecAttrLabel] = "Tether Remote (\(account))"
            let added = SecItemAdd(item as CFDictionary, nil)
            guard added == errSecSuccess else { throw SecureStoreError(status: added, operation: "write to") }
        } else if status != errSecSuccess {
            throw SecureStoreError(status: status, operation: "write to")
        }
    }

    public func remove(_ account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw SecureStoreError(status: status, operation: "delete from")
        }
    }
}

/// Files readable only by the user, for command-line tools that must not trigger Keychain
/// access prompts. Not for the apps.
public struct FileSecureStore: RemoteSecureStore {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    private func url(_ account: String) -> URL {
        let safe = account.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "." ? $0 : "_" }
        return directory.appending(path: String(safe))
    }

    public func data(for account: String) throws -> Data? {
        let url = url(account)
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try Data(contentsOf: url)
    }

    public func set(_ data: Data, for account: String) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let url = url(account)
        try data.write(to: url, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    public func remove(_ account: String) throws {
        let url = url(account)
        if FileManager.default.fileExists(atPath: url.path) {
            try FileManager.default.removeItem(at: url)
        }
    }
}

/// For tests and previews.
public final class MemorySecureStore: RemoteSecureStore {
    private let items = Mutex<[String: Data]>([:])

    public init() {}

    public func data(for account: String) throws -> Data? { items.withLock { $0[account] } }
    public func set(_ data: Data, for account: String) throws { items.withLock { $0[account] = data } }
    public func remove(_ account: String) throws { _ = items.withLock { $0.removeValue(forKey: account) } }
}

extension RemoteSecureStore {
    public func codable<T: Decodable>(_ type: T.Type, for account: String) throws -> T? {
        guard let data = try data(for: account) else { return nil }
        return try JSONDecoder().decode(T.self, from: data)
    }

    public func setCodable(_ value: some Encodable, for account: String) throws {
        try set(JSONEncoder().encode(value), for: account)
    }
}
