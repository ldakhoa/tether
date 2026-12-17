import Foundation
import TetherCore

// Managing simulators through `simctl`.

enum SimulatorCatalog {
    /// The catalog from `simctl list -j devicetypes runtimes`: every device type, and the
    /// available runtimes newest first, each with the device types it can run.
    static func parse(_ json: Data) throws -> DeviceCatalog {
        guard let root = try JSONSerialization.jsonObject(with: json) as? [String: Any] else {
            throw DeviceError.operationFailed("simctl returned a device list Tether cannot read.")
        }
        let types = (root["devicetypes"] as? [[String: Any]]) ?? []
        let templates: [DeviceTemplate] = types.compactMap { type in
            guard let id = type["identifier"] as? String, let name = type["name"] as? String,
                let platform = SimulatorMapping.platform(runtimeIdentifier: nil, platformIdentifier: nil, productFamily: type["productFamily"] as? String)
            else { return nil }
            return DeviceTemplate(
                id: id, name: name, platform: platform,
                modelIdentifier: (type["modelIdentifier"] as? String).flatMap { $0.isEmpty ? nil : $0 })
        }
        let runtimes: [OSRuntime] = ((root["runtimes"] as? [[String: Any]]) ?? []).compactMap { runtime in
            guard (runtime["isAvailable"] as? Bool) ?? true,
                let id = runtime["identifier"] as? String,
                let name = runtime["name"] as? String,
                let platform = SimulatorMapping.platform(runtimeIdentifier: id, platformIdentifier: runtime["platform"] as? String, productFamily: nil)
            else { return nil }
            let supported = ((runtime["supportedDeviceTypes"] as? [[String: Any]]) ?? []).compactMap { $0["identifier"] as? String }
            return OSRuntime(
                id: id, name: name, platform: platform,
                version: (runtime["version"] as? String) ?? SimulatorMapping.osVersion(fromRuntimeIdentifier: id) ?? "",
                supportedTemplateIDs: supported)
        }
        .sorted { lhs, rhs in
            if lhs.platform != rhs.platform { return lhs.platform.rawValue < rhs.platform.rawValue }
            return lhs.version.compare(rhs.version, options: .numeric) == .orderedDescending
        }
        // Newest first across platforms, as the contract asks; ties keep platform order.
        let ordered = runtimes.enumerated().sorted { lhs, rhs in
            let order = lhs.element.version.compare(rhs.element.version, options: .numeric)
            return order == .orderedSame ? lhs.offset < rhs.offset : order == .orderedDescending
        }.map(\.element)
        return DeviceCatalog(templates: templates, runtimes: ordered)
    }

    /// A name `simctl create` and Simulator.app accept: not empty, one line.
    static func validatedName(_ name: String) throws -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw DeviceError.operationFailed("A simulator needs a name.") }
        guard !trimmed.contains(where: \.isNewline) else { throw DeviceError.operationFailed("A simulator name must be one line.") }
        return trimmed
    }
}

/// Recheck the device in a fresh snapshot after any approval. Only pass an actual UDID
/// to simctl, which also accepts selectors such as "all" for an erase.
struct StoppedSimulator {
    private let device: DeviceDescriptor

    init(_ id: DeviceID, in devices: [DeviceDescriptor]) throws {
        guard UUID(uuidString: id.rawValue) != nil,
            let device = devices.first(where: { $0.id == id && $0.kind == .simulator && $0.platform != .android })
        else { throw DeviceError.deviceNotFound(id.rawValue) }
        guard device.state == .shutdown else {
            throw DeviceError.operationFailed("\(device.name) must be shut down first.")
        }
        self.device = device
    }

    func clone(name: String, using simctl: Simctl) async throws -> String {
        let name = try SimulatorCatalog.validatedName(name)
        // --set selects the source. The last positional argument selects the destination.
        var arguments = ["clone", device.id.rawValue, name]
        if let path = simctl.deviceSetPath { arguments.append(path.path) }
        let output = try await simctl.check(arguments, timeout: .seconds(120), operation: "to clone \(device.name)")
        let udid = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let copy = UUID(uuidString: udid), copy != UUID(uuidString: device.id.rawValue) else {
            throw DeviceError.operationFailed("simctl did not return a new simulator id for \(name).")
        }
        return copy.uuidString
    }

    func erase(using simctl: Simctl) async throws {
        try await simctl.check(["erase", device.id.rawValue], timeout: .seconds(120), operation: "to erase \(device.name)")
    }
}

extension SimulatorBackend {
    public var supportsDeviceManagement: Bool { true }

    public func catalog() async throws -> DeviceCatalog {
        let simctl = try await simctlOrThrow()
        let output = try await simctl.check(["list", "-j", "devicetypes", "runtimes"], timeout: .seconds(60), operation: "to list device types and runtimes")
        return try SimulatorCatalog.parse(Data(output.standardOutput.utf8))
    }

    /// Creates a shut-down simulator after checking the runtime can run the device type, so the
    /// caller gets a sentence instead of simctl's "Incompatible device".
    public func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        let name = try SimulatorCatalog.validatedName(name)
        let catalog = try await catalog()
        guard let template = catalog.templates.first(where: { $0.id == templateID }) else {
            throw DeviceError.operationFailed("There is no simulator device type \(templateID).")
        }
        guard let runtime = catalog.runtimes.first(where: { $0.id == runtimeID }) else {
            throw DeviceError.operationFailed("The runtime \(runtimeID) is not installed. Install it in Xcode > Settings > Components.")
        }
        guard runtime.supports(template) else {
            throw DeviceError.operationFailed("\(runtime.name) cannot run \(template.name).")
        }
        let simctl = try await simctlOrThrow()
        let output = try await simctl.check(["create", name, templateID, runtimeID], timeout: .seconds(120), operation: "to create \(name)")
        let udid = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        return try await createdDevice(udid: udid, name: name)
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        let simctl = try await simctlOrThrow()
        let source = try await StoppedSimulator(id, in: devices())
        let udid = try await source.clone(name: name, using: simctl)
        return try await createdDevice(udid: udid, name: name)
    }

    public func eraseSimulator(_ id: DeviceID) async throws {
        let simctl = try await simctlOrThrow()
        let device = try await StoppedSimulator(id, in: devices())
        try await device.erase(using: simctl)
        SimulatorBootState.shared.forget(id.rawValue)
    }

    private func createdDevice(udid: String, name: String) async throws -> DeviceDescriptor {
        // CoreSimulator notices the new device a moment after simctl returns.
        let deadline = ContinuousClock.now + .seconds(10)
        while true {
            if let device = try await devices().first(where: { $0.id.rawValue == udid }) { return device }
            guard ContinuousClock.now < deadline else {
                throw DeviceError.operationFailed("simctl created \(name) (\(udid)), but it does not appear in the device list.")
            }
            try await Task.sleep(for: .milliseconds(200))
        }
    }

    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        let name = try SimulatorCatalog.validatedName(name)
        guard try await devices().contains(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
        let simctl = try await simctlOrThrow()
        try await simctl.check(["rename", id.rawValue, name], timeout: .seconds(30), operation: "to rename the simulator")
    }

    /// Erases a shut-down simulator's apps, data and settings with `simctl erase`, which is Erase
    /// All Content and Settings. The simulator keeps its name, id, device type and runtime.
    /// Refuses a running one.
    public func wipeDeviceData(_ id: DeviceID) async throws {
        guard let device = try await devices().first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
        guard device.state == .shutdown else {
            throw DeviceError.operationFailed("\(device.name) is running. Shut it down before erasing it.")
        }
        let simctl = try await simctlOrThrow()
        try await simctl.check(["erase", id.rawValue], timeout: .seconds(120), operation: "to erase \(device.name)")
        SimulatorBootState.shared.forget(id.rawValue)
    }

    /// Shuts the simulator down when it is running, then deletes it and its data.
    public func deleteDevice(_ id: DeviceID) async throws {
        guard let device = try await devices().first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if device.state != .shutdown { try await shutdown(id) }
        let simctl = try await simctlOrThrow()
        try await simctl.check(["delete", id.rawValue], timeout: .seconds(120), operation: "to delete \(device.name)")
        SimulatorBootState.shared.forget(id.rawValue)
    }
}
