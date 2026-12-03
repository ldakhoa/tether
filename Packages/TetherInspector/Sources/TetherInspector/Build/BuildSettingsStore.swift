import Foundation
import TetherCore

/// The project, scheme and configuration last used to build for a device.
public struct RememberedBuildSettings: Hashable, Sendable, Codable {
    public var projectURL: URL
    /// Nil means "Automatic".
    public var scheme: String?
    public var configuration: BuildConfiguration

    public init(projectURL: URL, scheme: String? = nil, configuration: BuildConfiguration = .debug) {
        self.projectURL = projectURL
        self.scheme = scheme
        self.configuration = configuration
    }
}

public enum BuildConfiguration: String, Hashable, Sendable, Codable, CaseIterable, Identifiable {
    case debug = "Debug"
    case release = "Release"

    public var id: String { rawValue }
}

/// Where the Build tab keeps the last settings per device.
@MainActor
public protocol BuildSettingsStore: AnyObject {
    func settings(for device: DeviceID) -> RememberedBuildSettings?
    func save(_ settings: RememberedBuildSettings, for device: DeviceID)
}

/// Keeps the settings in user defaults, one JSON value per device.
@MainActor
public final class UserDefaultsBuildSettingsStore: BuildSettingsStore {
    private let defaults: UserDefaults
    private let keyPrefix: String

    public init(defaults: UserDefaults = .standard, keyPrefix: String = "TetherInspector.BuildSettings.") {
        self.defaults = defaults
        self.keyPrefix = keyPrefix
    }

    public func settings(for device: DeviceID) -> RememberedBuildSettings? {
        guard let data = defaults.data(forKey: keyPrefix + device.rawValue) else { return nil }
        return try? JSONDecoder().decode(RememberedBuildSettings.self, from: data)
    }

    public func save(_ settings: RememberedBuildSettings, for device: DeviceID) {
        guard let data = try? JSONEncoder().encode(settings) else { return }
        defaults.set(data, forKey: keyPrefix + device.rawValue)
    }
}

/// Keeps the settings in memory, for tests and previews.
@MainActor
public final class InMemoryBuildSettingsStore: BuildSettingsStore {
    public private(set) var values: [DeviceID: RememberedBuildSettings]

    public init(_ values: [DeviceID: RememberedBuildSettings] = [:]) {
        self.values = values
    }

    public func settings(for device: DeviceID) -> RememberedBuildSettings? { values[device] }
    public func save(_ settings: RememberedBuildSettings, for device: DeviceID) { values[device] = settings }
}
