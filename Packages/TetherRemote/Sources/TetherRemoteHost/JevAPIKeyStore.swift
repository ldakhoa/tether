#if os(macOS)
import Foundation
import TetherRemoteKit

/// A separate generic password for Jev. Never reuse file-backed pairing storage.
public actor JevAPIKeyStore {
    public static let didChange = Notification.Name("JevAPIKeyStore.didChange")
    private let storage: any RemoteSecureStore
    private let account = "OpenCode Console (Jev)"
    public nonisolated let persistent: Bool

    public init(service: String) {
        storage = KeychainSecureStore(service: service)
        persistent = true
    }

    /// Demo and test hosts never touch the login Keychain.
    public init(temporary: MemorySecureStore) {
        storage = temporary
        persistent = false
    }

    public func hasKey() throws -> Bool {
        if let keychain = storage as? KeychainSecureStore { return try keychain.contains(account) }
        return try storage.data(for: account) != nil
    }

    public func save(_ input: String) throws {
        let key = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty, key.utf8.count <= 4096, key.utf8.allSatisfy({ (33...126).contains($0) })
        else { throw RemoteToolRefusal("Enter an OpenCode Console API key without spaces.") }
        try storage.set(Data(key.utf8), for: account)
        notifySettings()
    }

    public func remove() throws {
        try storage.remove(account)
        notifySettings()
    }

    private func notifySettings() {
        Task { @MainActor in
            NotificationCenter.default.post(name: Self.didChange, object: nil)
        }
    }

    /// Read only on the host, just before the authenticated inference request.
    public func apiKey() throws -> String? {
        guard let data = try storage.data(for: account) else { return nil }
        guard let key = String(data: data, encoding: .utf8), !key.isEmpty else {
            throw RemoteToolRefusal("Replace the saved API key.")
        }
        return key
    }
}
#endif
