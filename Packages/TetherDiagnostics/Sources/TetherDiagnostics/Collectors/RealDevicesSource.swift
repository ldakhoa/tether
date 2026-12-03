import Foundation

/// iPhones and iPads connected to this Mac, from `xcrun devicectl list devices`: model, OS
/// version, connection, pairing and Developer Mode. No names and no identifiers; the names are
/// only handed to the scrubber, so a log line that mentions one is cleaned too.
public struct RealDevicesSource: DiagnosticSource {
    public let id = "real-devices"
    public let title = "Real Apple devices"
    public let summary = "Each real iPhone, iPad or other device CoreDevice knows: model, OS version, connection, pairing and Developer Mode. No names, no identifiers."
    public let primaryFile = "real-devices.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()
        var redactions: [String] = []
        let output = FileManager.default.temporaryDirectory.appending(path: "tether-devicectl-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: output) }

        lines.heading("Devices (xcrun devicectl list devices)")
        if await context.text(Tools.xcrun, ["devicectl", "list", "devices", "--json-output", output.filePath], into: &lines) != nil {
            if let data = try? Data(contentsOf: output), let devices = Self.devices(in: data) {
                if devices.isEmpty { lines.add("No devices listed.") }
                for (index, device) in devices.enumerated() {
                    lines.add(
                        "Device \(index + 1): \(device.model)  OS \(device.osVersion)  connection: \(device.connection)  pairing: \(device.pairing)  Developer Mode: \(device.developerMode)"
                    )
                    redactions += device.privateNames
                }
            } else {
                lines.failure("xcrun devicectl list devices", "its JSON could not be read")
            }
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Real devices: model, OS, connection, pairing and Developer Mode only.")],
            problems: lines.problems, redactions: redactions)
    }

    struct Device: Equatable {
        var model: String
        var osVersion: String
        var connection: String
        var pairing: String
        var developerMode: String
        /// The device's name, when the person chose one, to be removed wherever it appears.
        var privateNames: [String]
    }

    static func devices(in data: Data) -> [Device]? {
        guard
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let result = root["result"] as? [String: Any],
            let list = result["devices"] as? [[String: Any]]
        else { return nil }
        return list.map { entry in
            let hardware = entry["hardwareProperties"] as? [String: Any] ?? [:]
            let properties = entry["deviceProperties"] as? [String: Any] ?? [:]
            let connection = entry["connectionProperties"] as? [String: Any] ?? [:]
            let marketing = hardware["marketingName"] as? String
            let product = hardware["productType"] as? String
            let model = marketing ?? product ?? (hardware["deviceType"] as? String) ?? "unknown"
            var names: [String] = []
            if let name = properties["name"] as? String, isPrivate(name, model: model, hardware: hardware) { names.append(name) }
            for key in ["localHostnames", "potentialHostnames"] {
                names += (connection[key] as? [String] ?? []).filter { !$0.isEmpty }
            }
            let transport = connection["transportType"] as? String ?? "unknown"
            let tunnel = connection["tunnelState"] as? String
            return Device(
                model: [model, product.flatMap { $0 == model ? nil : "(\($0))" }].compactMap { $0 }.joined(separator: " "),
                osVersion: properties["osVersionNumber"] as? String ?? "unknown",
                connection: [transport, tunnel].compactMap { $0 }.joined(separator: ", "),
                pairing: connection["pairingState"] as? String ?? "unknown",
                developerMode: properties["developerModeStatus"] as? String ?? "unknown",
                privateNames: names)
        }
    }

    /// A name the person chose, as opposed to the factory name (`iPhone`) or the model's name.
    private static func isPrivate(_ name: String, model: String, hardware: [String: Any]) -> Bool {
        let generic = ["iphone", "ipad", "apple watch", "apple tv", "apple vision pro", "ipod touch", model.lowercased()]
        let lowered = name.trimmingCharacters(in: .whitespaces).lowercased()
        return !lowered.isEmpty && !generic.contains(lowered)
            && lowered != (hardware["deviceType"] as? String)?.lowercased()
    }
}

extension URL {
    var filePath: String { path(percentEncoded: false) }
}
