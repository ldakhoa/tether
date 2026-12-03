import Foundation

// Creating, renaming, deleting and starting devices a backend owns (simulators, emulators).

public struct BootOptions: Hashable, Sendable, Codable {
    /// Start without the background services testing does not use (Siri, Spotlight indexing,
    /// iCloud, News…), which makes a simulator boot faster and use less memory.
    public var slim: Bool

    public init(slim: Bool = false) {
        self.slim = slim
    }
}

/// A kind of device a backend can create, e.g. the "iPhone 17 Pro" simulator.
public struct DeviceTemplate: Identifiable, Hashable, Sendable, Codable {
    /// The backend's identifier, e.g. "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro".
    public let id: String
    public var name: String
    public var platform: DevicePlatform
    public var modelIdentifier: String?

    public init(id: String, name: String, platform: DevicePlatform, modelIdentifier: String? = nil) {
        self.id = id
        self.name = name
        self.platform = platform
        self.modelIdentifier = modelIdentifier
    }
}

/// An installed OS a new device can run.
public struct OSRuntime: Identifiable, Hashable, Sendable, Codable {
    /// The backend's identifier, e.g. "com.apple.CoreSimulator.SimRuntime.iOS-27-0".
    public let id: String
    /// e.g. "iOS 27.0".
    public var name: String
    public var platform: DevicePlatform
    public var version: String
    /// Templates this OS can run. Empty means the backend does not say; go by `platform`.
    public var supportedTemplateIDs: [String]

    public init(id: String, name: String, platform: DevicePlatform, version: String, supportedTemplateIDs: [String] = []) {
        self.id = id
        self.name = name
        self.platform = platform
        self.version = version
        self.supportedTemplateIDs = supportedTemplateIDs
    }

    public func supports(_ template: DeviceTemplate) -> Bool {
        supportedTemplateIDs.isEmpty ? template.platform == platform : supportedTemplateIDs.contains(template.id)
    }
}

/// Everything a backend can create devices from.
public struct DeviceCatalog: Hashable, Sendable, Codable {
    public var templates: [DeviceTemplate]
    /// Newest first.
    public var runtimes: [OSRuntime]

    public init(templates: [DeviceTemplate] = [], runtimes: [OSRuntime] = []) {
        self.templates = templates
        self.runtimes = runtimes
    }

    /// The newest OS that can run `template`.
    public func newestRuntime(for template: DeviceTemplate) -> OSRuntime? {
        runtimes.first { $0.supports(template) }
    }
}

/// One backend's catalog, as `DeviceRegistry.catalogs()` returns it.
public struct BackendCatalog: Identifiable, Hashable, Sendable {
    public var backendID: String
    public var displayName: String
    public var catalog: DeviceCatalog

    public var id: String { backendID }

    public init(backendID: String, displayName: String, catalog: DeviceCatalog) {
        self.backendID = backendID
        self.displayName = displayName
        self.catalog = catalog
    }
}
