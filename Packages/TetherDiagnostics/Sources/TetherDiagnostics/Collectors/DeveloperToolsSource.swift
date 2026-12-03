import Foundation

/// Xcode and the simulators. Only reads: `xcode-select -p`, `xcodebuild -version` and
/// `xcrun simctl list …`. A simulator keeps its name only when it is its device type's name.
public struct DeveloperToolsSource: DiagnosticSource {
    public let id = "developer-tools"
    public let title = "Developer tools"
    public let summary = "The selected Xcode and its version, the simulator runtimes, and each simulator's identifier, device type, runtime, state and availability."
    public let primaryFile = "developer-tools.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()

        lines.heading("Xcode")
        if let path = await context.text(Tools.xcodeSelect, ["-p"], into: &lines) {
            lines.field("Developer folder", path.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        if let version = await context.text(Tools.xcodebuild, ["-version"], into: &lines) {
            for line in version.split(whereSeparator: \.isNewline) { lines.add(String(line)) }
        }

        lines.heading("Simulator runtimes")
        var runtimeNames: [String: String] = [:]
        if let json = await context.text(Tools.xcrun, ["simctl", "list", "runtimes", "-j"], into: &lines) {
            switch Self.parseRuntimes(json) {
            case .success(let runtimes):
                if runtimes.isEmpty { lines.add("None installed.") }
                for runtime in runtimes {
                    runtimeNames[runtime.identifier] = runtime.name
                    lines.add("\(runtime.name)  version \(runtime.version)  build \(runtime.build)  \(runtime.available ? "available" : "unavailable")")
                }
            case .failure(let reason):
                lines.failure("xcrun simctl list runtimes -j", reason.description)
            }
        }

        lines.heading("Simulators")
        var typeNames: [String: String] = [:]
        if let json = await context.text(Tools.xcrun, ["simctl", "list", "devicetypes", "-j"], into: &lines) {
            switch Self.parseDeviceTypes(json) {
            case .success(let names): typeNames = names
            case .failure(let reason): lines.failure("xcrun simctl list devicetypes -j", reason.description)
            }
        }
        if let json = await context.text(Tools.xcrun, ["simctl", "list", "devices", "-j"], into: &lines) {
            switch Self.parseDevices(json) {
            case .success(let devices):
                if devices.isEmpty { lines.add("None.") }
                let rows = devices.map { device -> (String, String) in
                    let runtime = runtimeNames[device.runtime] ?? Self.shortRuntime(device.runtime)
                    let typeName = typeNames[device.typeIdentifier] ?? Self.fallbackTypeName(device.typeIdentifier)
                    let name = Self.keepsName(device.name, typeName: typeName, typeIdentifier: device.typeIdentifier) ? device.name : "<renamed>"
                    let availability = device.available ? "available" : "unavailable" + (device.availabilityError.map { " (\($0))" } ?? "")
                    let type = Self.shortType(device.typeIdentifier)
                    return (
                        "\(runtime) \(type) \(device.udid)",
                        "\(device.udid)  name: \(name)  type: \(type)  runtime: \(runtime)  state: \(device.state)  \(availability)"
                    )
                }
                for row in rows.sorted(by: { $0.0 < $1.0 }) { lines.add(row.1) }
            case .failure(let reason):
                lines.failure("xcrun simctl list devices -j", reason.description)
            }
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Xcode, simulator runtimes and simulators; simulator names the person chose are shown as <renamed>.")],
            problems: lines.problems)
    }

    // MARK: Parsing

    struct Runtime: Equatable {
        var identifier: String
        var name: String
        var version: String
        var build: String
        var available: Bool
    }

    struct Simulator: Equatable {
        var udid: String
        var name: String
        var typeIdentifier: String
        var runtime: String
        var state: String
        var available: Bool
        var availabilityError: String?
    }

    static func parseRuntimes(_ json: String) -> Result<[Runtime], ParseFailure> {
        guard let root = object(json), let list = root["runtimes"] as? [[String: Any]] else { return .failure(ParseFailure()) }
        let runtimes = list.map { entry in
            Runtime(
                identifier: entry["identifier"] as? String ?? "",
                name: entry["name"] as? String ?? (entry["identifier"] as? String).map(shortRuntime) ?? "unknown",
                version: entry["version"] as? String ?? "?",
                build: entry["buildversion"] as? String ?? "?",
                available: entry["isAvailable"] as? Bool ?? (entry["availability"] as? String)?.contains("available") ?? false)
        }
        return .success(runtimes.sorted { $0.name < $1.name })
    }

    static func parseDeviceTypes(_ json: String) -> Result<[String: String], ParseFailure> {
        guard let root = object(json), let list = root["devicetypes"] as? [[String: Any]] else { return .failure(ParseFailure()) }
        var names: [String: String] = [:]
        for entry in list {
            if let identifier = entry["identifier"] as? String, let name = entry["name"] as? String { names[identifier] = name }
        }
        return .success(names)
    }

    static func parseDevices(_ json: String) -> Result<[Simulator], ParseFailure> {
        guard let root = object(json), let byRuntime = root["devices"] as? [String: [[String: Any]]] else { return .failure(ParseFailure()) }
        var devices: [Simulator] = []
        for (runtime, list) in byRuntime {
            for entry in list {
                guard let udid = entry["udid"] as? String else { continue }
                devices.append(
                    Simulator(
                        udid: udid,
                        name: entry["name"] as? String ?? "",
                        typeIdentifier: entry["deviceTypeIdentifier"] as? String ?? "",
                        runtime: runtime,
                        state: entry["state"] as? String ?? "unknown",
                        available: entry["isAvailable"] as? Bool ?? false,
                        availabilityError: (entry["availabilityError"] as? String).flatMap { $0.isEmpty ? nil : $0 }))
            }
        }
        return .success(devices)
    }

    struct ParseFailure: Error, CustomStringConvertible {
        var description: String { "the output is not the JSON that was expected" }
    }

    private static func object(_ json: String) -> [String: Any]? {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any]
    }

    /// `iOS-26-2` from `com.apple.CoreSimulator.SimRuntime.iOS-26-2`.
    static func shortRuntime(_ identifier: String) -> String {
        identifier.replacingOccurrences(of: "com.apple.CoreSimulator.SimRuntime.", with: "")
    }

    /// `iPhone-17-Pro` from `com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro`.
    static func shortType(_ identifier: String) -> String {
        identifier.isEmpty ? "unknown" : identifier.replacingOccurrences(of: "com.apple.CoreSimulator.SimDeviceType.", with: "")
    }

    private static func fallbackTypeName(_ identifier: String) -> String {
        shortType(identifier).replacingOccurrences(of: "-", with: " ")
    }

    /// A name is kept when it is the device type's name (or the type identifier spelled with spaces).
    static func keepsName(_ name: String, typeName: String, typeIdentifier: String) -> Bool {
        if name == typeName { return true }
        func squash(_ text: String) -> String { text.lowercased().filter { $0.isLetter || $0.isNumber } }
        return !typeIdentifier.isEmpty && squash(name) == squash(shortType(typeIdentifier)) && !name.isEmpty
    }
}
