import Foundation
import TetherCore

/// A push notification payload saved under a name, to send again later.
public struct SavedPushPayload: Identifiable, Hashable, Sendable, Codable {
    public var name: String
    /// The JSON as it was typed.
    public var json: String
    public var id: String { name }

    public init(name: String, json: String) {
        self.name = name
        self.json = json
    }
}

/// A link saved under a name. The URL may hold `{name}` placeholders, filled in before it opens.
public struct SavedDeepLink: Identifiable, Hashable, Sendable, Codable {
    public var name: String
    public var url: String
    public var id: String { name }

    public init(name: String, url: String) {
        self.name = name
        self.url = url
    }
}

/// What the App Actions tab remembers for one device.
public struct RememberedAppActions: Hashable, Sendable, Codable {
    /// The app the push, permission and relaunch actions act on.
    public var targetBundleID: String?
    /// The language, region and time zone of the last relaunch.
    public var launchOverrides: LaunchOverrides

    public init(targetBundleID: String? = nil, launchOverrides: LaunchOverrides = LaunchOverrides()) {
        self.targetBundleID = targetBundleID
        self.launchOverrides = launchOverrides
    }
}

/// Where the App Actions tab keeps its choices per device, and the payloads and links saved
/// for every device.
@MainActor
public protocol AppActionsStore: AnyObject {
    func actions(for device: DeviceID) -> RememberedAppActions?
    func save(_ actions: RememberedAppActions, for device: DeviceID)
    func savedPayloads() -> [SavedPushPayload]
    func savePayloads(_ payloads: [SavedPushPayload])
    func savedLinks() -> [SavedDeepLink]
    func saveLinks(_ links: [SavedDeepLink])
}

/// Keeps everything in user defaults as JSON: one value per device, one for the saved payloads
/// and one for the saved links.
@MainActor
public final class UserDefaultsAppActionsStore: AppActionsStore {
    private let defaults: UserDefaults
    private let keyPrefix: String

    public init(defaults: UserDefaults = .standard, keyPrefix: String = "TetherInspector.AppActions.") {
        self.defaults = defaults
        self.keyPrefix = keyPrefix
    }

    public func actions(for device: DeviceID) -> RememberedAppActions? {
        read(RememberedAppActions.self, key: "Device." + device.rawValue)
    }

    public func save(_ actions: RememberedAppActions, for device: DeviceID) {
        write(actions, key: "Device." + device.rawValue)
    }

    public func savedPayloads() -> [SavedPushPayload] { read([SavedPushPayload].self, key: "Payloads") ?? [] }
    public func savePayloads(_ payloads: [SavedPushPayload]) { write(payloads, key: "Payloads") }
    public func savedLinks() -> [SavedDeepLink] { read([SavedDeepLink].self, key: "Links") ?? [] }
    public func saveLinks(_ links: [SavedDeepLink]) { write(links, key: "Links") }

    private func read<Value: Decodable>(_ type: Value.Type, key: String) -> Value? {
        guard let data = defaults.data(forKey: keyPrefix + key) else { return nil }
        return try? JSONDecoder().decode(type, from: data)
    }

    private func write<Value: Encodable>(_ value: Value, key: String) {
        guard let data = try? JSONEncoder().encode(value) else { return }
        defaults.set(data, forKey: keyPrefix + key)
    }
}

/// Keeps everything in memory, for tests and previews.
@MainActor
public final class InMemoryAppActionsStore: AppActionsStore {
    public private(set) var values: [DeviceID: RememberedAppActions]
    public private(set) var payloads: [SavedPushPayload]
    public private(set) var links: [SavedDeepLink]

    public init(
        _ values: [DeviceID: RememberedAppActions] = [:],
        payloads: [SavedPushPayload] = [],
        links: [SavedDeepLink] = []
    ) {
        self.values = values
        self.payloads = payloads
        self.links = links
    }

    public func actions(for device: DeviceID) -> RememberedAppActions? { values[device] }
    public func save(_ actions: RememberedAppActions, for device: DeviceID) { values[device] = actions }
    public func savedPayloads() -> [SavedPushPayload] { payloads }
    public func savePayloads(_ payloads: [SavedPushPayload]) { self.payloads = payloads }
    public func savedLinks() -> [SavedDeepLink] { links }
    public func saveLinks(_ links: [SavedDeepLink]) { self.links = links }
}
