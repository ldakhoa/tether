import Foundation
import Security

/// The signed-in session, kept only with `-LakesideRemember YES`: a Keychain generic password
/// whose service is the app's bundle identifier and whose account is `session`, holding the email.
enum SessionStore {
    private static var service: String { Bundle.main.bundleIdentifier ?? "com.example.LakesideDemo" }
    private static let account = "session"

    private static var query: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    /// The stored email, if there is one.
    static func read() -> String? {
        var query = query
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    @discardableResult
    static func store(_ email: String) -> Bool {
        let data = Data(email.utf8)
        let update = SecItemUpdate(query as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if update == errSecSuccess { return true }
        var item = query
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
        return SecItemAdd(item as CFDictionary, nil) == errSecSuccess
    }

    /// Removes the session; true when there was one.
    @discardableResult
    static func remove() -> Bool {
        SecItemDelete(query as CFDictionary) == errSecSuccess
    }
}
