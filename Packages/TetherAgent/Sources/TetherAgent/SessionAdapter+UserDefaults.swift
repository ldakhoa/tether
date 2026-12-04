import Foundation
import TetherCore
internal import TetherCoreFFI

// The preferences half of `FfiSessionHost`: `TetherCore.AppActionsSession`'s calls that read and
// change what an installed app has saved in its UserDefaults. A session that is not an
// `AppActionsSession`, or whose `appActions` leaves `.userDefaults` out, throws the `unsupported`
// error a missing capability does.
//
// A value crosses as JSON text in which a date is `{"$date": "…"}` and data is `{"$data": "…"}`
// (see `DefaultsValue.init(json:)`), so the types of a property list survive the trip.

extension SessionAdapter {
    func userDefaults(bundleId: String, domain: String?) async throws -> [FfiDefaultsDomainContents] {
        let preferences = try preferencesSession("reading an app's preferences")
        let contents = try await bridging { try await preferences.userDefaults(of: bundleId, in: domain) }
        return contents.map { contents in
            let entries = Dictionary(uniqueKeysWithValues: contents.entries.map { ($0.key, $0.value) })
            return FfiDefaultsDomainContents(
                name: contents.domain.name,
                kind: contents.domain.kind.rawValue,
                entriesJson: DefaultsValue.dictionary(entries).json()
            )
        }
    }

    func setUserDefault(bundleId: String, domain: String?, key: String, valueJson: String) async throws {
        let preferences = try preferencesSession("changing an app's preferences")
        let value = try Self.defaultsValue(fromJSON: valueJson)
        try await bridging { try await preferences.setUserDefault(value, forKey: key, in: domain, of: bundleId) }
    }

    func removeUserDefault(bundleId: String, domain: String?, key: String) async throws -> Bool {
        let preferences = try preferencesSession("changing an app's preferences")
        return try await bridging { try await preferences.removeUserDefault(forKey: key, in: domain, of: bundleId) }
    }

    /// The session as an `AppActionsSession` that can read and change preferences.
    private func preferencesSession(_ operation: String) throws -> any AppActionsSession {
        guard let actions = session as? any AppActionsSession, actions.appActions.contains(.userDefaults) else {
            throw FfiDeviceError.Unsupported(operation: operation)
        }
        return actions
    }

    /// One JSON value, as `JSONSerialization` reads it, turned into a preference value.
    static func defaultsValue(fromJSON text: String) throws -> DefaultsValue {
        let object: Any
        do {
            object = try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
        } catch {
            throw FfiDeviceError.OperationFailed(message: "The value is not valid JSON: \(error.localizedDescription)")
        }
        do {
            return try DefaultsValue(json: object)
        } catch {
            throw FfiDeviceError.OperationFailed(message: error.localizedDescription)
        }
    }
}
