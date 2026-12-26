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

    /// Every iPhone and iPad the installed runtimes can run, from the output `parse` reads.
    /// `integratedScreens` counts the built-in screens of a device type from its bundle.
    static func blueprints(_ json: Data, metal: Bool, integratedScreens: (String) -> UInt) throws -> [DeviceBlueprint] {
        let catalog = try parse(json)
        let root = try JSONSerialization.jsonObject(with: json) as? [String: Any]
        func rows(_ key: String) -> [String: [String: Any]] {
            Dictionary(((root?[key] as? [[String: Any]]) ?? []).compactMap { row in
                (row["identifier"] as? String).map { ($0, row) }
            }, uniquingKeysWith: { first, _ in first })
        }
        let types = rows("devicetypes")
        let architectures = rows("runtimes").mapValues { ($0["supportedArchitectures"] as? [String]) ?? [] }
        let forms = types.mapValues { type in
            SimulatorMapping.form(
                productFamily: type["productFamily"] as? String,
                integratedScreens: (type["bundlePath"] as? String).map(integratedScreens) ?? 0)
        }
        return catalog.runtimes.filter { $0.platform == .iOS }.flatMap { runtime in
            catalog.templates.filter { [.iOS, .iPadOS].contains($0.platform) && runtime.supports($0) }.map { template in
                DeviceBlueprint(
                    templateID: template.id, runtimeID: runtime.id, platform: template.platform, modelName: template.name,
                    osVersion: runtime.version,
                    facts: DeviceFacts(
                        deviceType: template.id, form: forms[template.id] ?? nil,
                        architectures: architectures[runtime.id] ?? [], metal: metal),
                    capabilities: SimulatorMapping.inventoryCapabilities(for: template.platform))
            }
        }
    }

    /// Every iPhone and iPad this Mac's simulator tools know, with the systems each could run once
    /// they are installed, from the output `parse` reads.
    static func models(_ json: Data, metal: Bool, integratedScreens: (String) -> UInt) throws -> [DeviceBlueprint] {
        let root = try JSONSerialization.jsonObject(with: json) as? [String: Any]
        let types = Dictionary(((root?["devicetypes"] as? [[String: Any]]) ?? []).compactMap { row in
            (row["identifier"] as? String).map { ($0, row) }
        }, uniquingKeysWith: { first, _ in first })
        #if arch(arm64)
        let architectures = ["arm64"]
        #else
        let architectures = ["x86_64"]
        #endif
        return try parse(json).templates.compactMap { template in
            guard [.iOS, .iPadOS].contains(template.platform), let type = types[template.id] else { return nil }
            // A type without a last system names one far out of reach.
            let newest = (type["maxRuntimeVersionString"] as? String).flatMap { text in
                (text.split(separator: ".").first.flatMap { Int($0) } ?? .max) < 1000 ? text : nil
            }
            let form = SimulatorMapping.form(
                productFamily: type["productFamily"] as? String,
                integratedScreens: (type["bundlePath"] as? String).map(integratedScreens) ?? 0)
            return DeviceBlueprint(
                templateID: template.id, runtimeID: "", platform: template.platform, modelName: template.name, osVersion: "",
                facts: DeviceFacts(deviceType: template.id, form: form, architectures: architectures, metal: metal),
                capabilities: SimulatorMapping.inventoryCapabilities(for: template.platform),
                systems: DeviceBlueprint.Systems(oldest: type["minRuntimeVersionString"] as? String, newest: newest))
        }
    }

    /// The built-in screens a device type's `capabilities.plist` lists; 0 when it cannot be read.
    static func integratedScreens(bundlePath: String) -> UInt {
        let file = URL(filePath: bundlePath).appending(path: "Contents/Resources/capabilities.plist")
        guard let data = try? Data(contentsOf: file),
              let root = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let displays = (root["capabilities"] as? [String: Any])?["displays"] as? [[String: Any]] else { return 0 }
        return UInt(displays.count(where: { $0["displayType"] as? String == "integrated" }))
    }

    /// A name `simctl create` and Simulator.app accept: not empty, one line.
    static func validatedName(_ name: String) throws -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw DeviceError.operationFailed("A simulator needs a name.") }
        guard !trimmed.contains(where: \.isNewline) else { throw DeviceError.operationFailed("A simulator name must be one line.") }
        return trimmed
    }
}

extension Simctl {
    /// Clones the simulator `udid` of this set as `name` and returns the new simulator's ID.
    func clone(
        _ udid: String, name: String, into destination: URL?, timeout: Duration, operation: String
    ) async throws -> String {
        let name = try SimulatorCatalog.validatedName(name)
        // --set selects the source. The last positional argument selects the destination.
        let arguments = ["clone", udid, name] + (destination.map { [$0.path] } ?? [])
        let output = try await check(arguments, timeout: timeout, operation: operation)
        let made = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let copy = UUID(uuidString: made), copy != UUID(uuidString: udid) else {
            throw DeviceError.operationFailed("simctl did not return a new simulator id for \(name).")
        }
        return copy.uuidString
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

    func clone(name: String, using simctl: Simctl, timeout: Duration = .seconds(120)) async throws -> String {
        try await simctl.clone(
            device.id.rawValue, name: name, into: simctl.deviceSetPath, timeout: timeout, operation: "to clone \(device.name)")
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

    /// Every iPhone and iPad simulator the installed runtimes can run, and after them every model
    /// with the systems it could run.
    public func blueprints() async throws -> [DeviceBlueprint] {
        let simctl = try await simctlOrThrow()
        let output = try await simctl.check(["list", "-j", "devicetypes", "runtimes"], timeout: .seconds(60), operation: "to list device types and runtimes")
        let json = Data(output.standardOutput.utf8)
        let blueprints = try SimulatorCatalog.blueprints(
            json, metal: Self.hasMetal, integratedScreens: SimulatorCatalog.integratedScreens(bundlePath:))
            + SimulatorCatalog.models(
                json, metal: Self.hasMetal, integratedScreens: SimulatorCatalog.integratedScreens(bundlePath:))
        guard sandbox != nil else { return blueprints }
        return blueprints.map(SimulatorSandbox.offer)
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
        let udid: String
        do {
            let output = try await simctl.check(["create", name, templateID, runtimeID], timeout: createTimeout, operation: "to create \(name)")
            udid = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        } catch {
            throw await named(error, deviceID: nil)
        }
        await serviceRecovery?.noteSuccess(deviceID: nil)
        return try await createdDevice(udid: udid, name: name)
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        let simctl = try await simctlOrThrow()
        let source = try await StoppedSimulator(id, in: devices())
        let udid: String
        do {
            udid = try await source.clone(name: name, using: simctl, timeout: createTimeout)
        } catch {
            throw await named(error, deviceID: id.rawValue)
        }
        await serviceRecovery?.noteSuccess(deviceID: id.rawValue)
        return try await createdDevice(udid: udid, name: name)
    }

    /// Makes a new simulator in this backend's own set from the shut-down simulator `source` of the
    /// set at `set`. CoreSimulator gives it a new ID and files of its own; `source` stays as it is.
    public func importSimulator(_ source: DeviceID, from set: URL, name: String) async throws -> DeviceDescriptor {
        let own = try await simctlOrThrow()
        guard UUID(uuidString: source.rawValue) != nil, let destination = own.deviceSetPath else {
            throw DeviceError.operationFailed("A saved simulator can only be copied into a private device set.")
        }
        let udid = try await own.using(deviceSet: set)
            .clone(
                source.rawValue, name: name, into: destination, timeout: createTimeout,
                operation: "to copy the saved simulator")
        await serviceRecovery?.noteSuccess(deviceID: nil)
        return try await createdDevice(udid: udid, name: name)
    }

    /// Deletes the shut-down simulator `id` of the set at `set`, which must be one this process
    /// made and nobody else uses.
    public func deleteSimulator(_ id: DeviceID, from set: URL) async throws {
        guard UUID(uuidString: id.rawValue) != nil else { throw DeviceError.deviceNotFound(id.rawValue) }
        try await simctlOrThrow().using(deviceSet: set)
            .check(["delete", id.rawValue], timeout: .seconds(120), operation: "to remove the copied files")
    }

    public func eraseSimulator(_ id: DeviceID) async throws {
        let simctl = try await simctlOrThrow()
        // As CoreSimulator lists it: a device shown as unavailable for its missing data is
        // shut down and can be erased.
        let device = try await StoppedSimulator(id, in: listedDevices())
        do {
            try await device.erase(using: simctl)
        } catch {
            throw await named(error, deviceID: id.rawValue)
        }
        SimulatorBootState.shared.forget(id.rawValue)
        if let serviceRecovery {
            await serviceRecovery.noteSuccess(deviceID: id.rawValue)
            await refreshList()
        }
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

    /// The folder that holds the simulator's `device.plist` and its data, in the device set.
    public func deviceFootprint(_ id: DeviceID) async -> DeviceFootprint? {
        guard let path = await dataPath(of: id) else { return nil }
        return DeviceFootprint(folder: URL(filePath: path, directoryHint: .isDirectory).deletingLastPathComponent())
    }

    /// Shuts the simulator down when it is running, then deletes it and its data.
    public func deleteDevice(_ id: DeviceID) async throws {
        guard let device = try await devices().first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if device.state != .shutdown { try await shutdown(id) }
        let simctl = try await simctlOrThrow()
        try await simctl.check(["delete", id.rawValue], timeout: .seconds(120), operation: "to delete \(device.name)")
        SimulatorBootState.shared.forget(id.rawValue)
        sandbox?.forget(id.rawValue)
    }
}
