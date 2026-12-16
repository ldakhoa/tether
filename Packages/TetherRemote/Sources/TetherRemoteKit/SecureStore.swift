import Foundation
import Security
import Synchronization

/// Where long-term keys and pairings live: the Keychain (`KeychainSecureStore`), or files only
/// the person can read (`FileSecureStore`) for a Mac build signed ad hoc and the command-line
/// host.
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

    /// Check the item's presence without retrieving its password.
    public func contains(_ account: String) throws -> Bool {
        let status = SecItemCopyMatching(query(account) as CFDictionary, nil)
        if status == errSecItemNotFound { return false }
        guard status == errSecSuccess else { throw SecureStoreError(status: status, operation: "check") }
        return true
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

/// One file per account, readable and writable only by the person, in a folder only they can
/// open (0600 files in a 0700 folder). For a Mac build signed ad hoc, whose Keychain items would
/// ask for the login password after every rebuild (see `CodeSigningKind` in TetherCore), and for
/// command-line tools that must not trigger Keychain prompts.
///
/// A write goes to a new file in the same folder, created with those permissions from the
/// start, and then takes the old file's place in one rename, so a reader sees the old contents
/// or the new ones and never a part. Links are not followed, and an account whose file is
/// anything but a regular file fails instead of being read.
public struct FileSecureStore: RemoteSecureStore {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    /// The file for an account. Characters other than letters, digits, `-` and `.` become `_`,
    /// and a leading `.` too, so an account never names a file outside `directory` or one of
    /// the temporary files a write makes.
    public func url(for account: String) -> URL {
        var name = String(account.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "." ? $0 : "_" })
        if name.isEmpty || name.hasPrefix(".") { name = "_" + name.drop { $0 == "." } }
        return directory.appending(path: name, directoryHint: .notDirectory)
    }

    public func data(for account: String) throws -> Data? {
        let path = url(for: account).path(percentEncoded: false)
        let descriptor = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
        guard descriptor >= 0 else {
            if errno == ENOENT { return nil }
            throw FileSecureStoreError(operation: "read", account: account, code: errno)
        }
        defer { close(descriptor) }
        var info = stat()
        guard fstat(descriptor, &info) == 0 else {
            throw FileSecureStoreError(operation: "read", account: account, code: errno)
        }
        guard info.st_mode & S_IFMT == S_IFREG else {
            throw FileSecureStoreError(operation: "read", account: account, code: EFTYPE)
        }
        do {
            return try FileHandle(fileDescriptor: descriptor, closeOnDealloc: false).readToEnd() ?? Data()
        } catch {
            throw FileSecureStoreError(operation: "read", account: account, code: EIO)
        }
    }

    public func set(_ data: Data, for account: String) throws {
        try prepareDirectory(account: account)
        let destination = url(for: account)
        let temporary = directory.appending(
            path: ".\(destination.lastPathComponent).\(UUID().uuidString)", directoryHint: .notDirectory
        ).path(percentEncoded: false)
        let descriptor = open(temporary, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard descriptor >= 0 else {
            throw FileSecureStoreError(operation: "write", account: account, code: errno)
        }
        var replaced = false
        defer {
            if !replaced { unlink(temporary) }
        }
        let failure = Self.writeAll(data, to: descriptor)
        close(descriptor)
        if let failure { throw FileSecureStoreError(operation: "write", account: account, code: failure) }
        guard rename(temporary, destination.path(percentEncoded: false)) == 0 else {
            throw FileSecureStoreError(operation: "write", account: account, code: errno)
        }
        replaced = true
    }

    public func remove(_ account: String) throws {
        guard unlink(url(for: account).path(percentEncoded: false)) == 0 || errno == ENOENT else {
            throw FileSecureStoreError(operation: "remove", account: account, code: errno)
        }
    }

    /// Writes every byte and flushes it to disk. The `errno` value when that failed.
    private static func writeAll(_ data: Data, to descriptor: Int32) -> Int32? {
        data.withUnsafeBytes { buffer -> Int32? in
            var offset = 0
            while offset < buffer.count, let base = buffer.baseAddress {
                let count = write(descriptor, base.advanced(by: offset), buffer.count - offset)
                if count < 0 {
                    if errno == EINTR { continue }
                    return errno
                }
                offset += count
            }
            return fsync(descriptor) == 0 ? nil : errno
        }
    }

    /// Makes the folder (and any missing parent) and keeps it closed to everyone else: 0700,
    /// even when it was there already with wider permissions. A link in its place is refused.
    private func prepareDirectory(account: String) throws {
        do {
            try FileManager.default.createDirectory(at: directory.deletingLastPathComponent(), withIntermediateDirectories: true)
        } catch {
            throw FileSecureStoreError(operation: "write", account: account, code: EACCES)
        }
        // Without a trailing slash, which would make lstat follow a link.
        var path = directory.path(percentEncoded: false)
        while path.count > 1, path.hasSuffix("/") { path.removeLast() }
        if mkdir(path, 0o700) != 0, errno != EEXIST {
            throw FileSecureStoreError(operation: "write", account: account, code: errno)
        }
        var info = stat()
        guard lstat(path, &info) == 0 else {
            throw FileSecureStoreError(operation: "write", account: account, code: errno)
        }
        guard info.st_mode & S_IFMT == S_IFDIR else {
            throw FileSecureStoreError(operation: "write", account: account, code: ENOTDIR)
        }
        if info.st_mode & 0o777 != 0o700, chmod(path, 0o700) != 0 {
            throw FileSecureStoreError(operation: "write", account: account, code: errno)
        }
    }
}

/// A `FileSecureStore` call failed: what it was doing, for which account, and why.
public struct FileSecureStoreError: Error, LocalizedError, Equatable {
    public let operation: String
    public let account: String
    /// The `errno` value.
    public let code: Int32

    public init(operation: String, account: String, code: Int32) {
        self.operation = operation
        self.account = account
        self.code = code
    }

    public var errorDescription: String? {
        "Could not \(operation) the file for “\(account)”: \(String(cString: strerror(code)))."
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
