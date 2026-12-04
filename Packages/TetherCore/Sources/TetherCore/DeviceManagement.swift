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

extension DeviceCatalog {
    /// The device type and OS an agent's words name: `model` is a device type name (case does not
    /// matter) or identifier, `osVersion` a version such as "26.3", an OS name such as "iOS 26.3"
    /// or an identifier; without one, the newest OS that supports the type. A name that matches
    /// nothing fails with the choices there are. Android templates are never chosen: only Apple
    /// simulators are created this way.
    public func resolve(model: String, osVersion: String?) throws -> (template: DeviceTemplate, runtime: OSRuntime) {
        let candidates = templates.filter { $0.platform != .android }
        let wanted = model.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = candidates.filter {
            $0.id.caseInsensitiveCompare(wanted) == .orderedSame || $0.name.caseInsensitiveCompare(wanted) == .orderedSame
        }
        guard let template = matches.first else {
            let names = candidates.filter { newestRuntime(for: $0) != nil }.map(\.name)
            throw DeviceError.operationFailed(
                "There is no simulator device type called \"\(wanted)\". The ones that can be created here: \(names.joined(separator: ", ")).")
        }
        guard matches.count == 1 else {
            throw DeviceError.operationFailed(
                "\"\(wanted)\" matches more than one device type: \(matches.map(\.id).joined(separator: ", ")). Use the identifier.")
        }
        let supported = runtimes.filter { $0.supports(template) }
        guard !supported.isEmpty else {
            throw DeviceError.operationFailed("No installed OS can run the \(template.name).")
        }
        guard let osVersion = osVersion?.trimmingCharacters(in: .whitespacesAndNewlines), !osVersion.isEmpty else {
            return (template, supported[0])
        }
        guard let runtime = supported.first(where: { $0.matches(version: osVersion) }) else {
            throw DeviceError.operationFailed(
                "No installed OS called \"\(osVersion)\" can run the \(template.name). Installed: \(supported.map(\.name).joined(separator: ", ")).")
        }
        return (template, runtime)
    }
}

extension OSRuntime {
    /// Whether `text` names this OS: its identifier, its name ("iOS 26.3"), its version ("26.3",
    /// also when the full version is "26.3.1"), or the version with the platform name left out.
    func matches(version text: String) -> Bool {
        let wanted = text.lowercased()
        if id.lowercased() == wanted || name.lowercased() == wanted { return true }
        let own = version.lowercased()
        return own == wanted || own.hasPrefix(wanted + ".") || name.lowercased().hasSuffix(" " + wanted)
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
