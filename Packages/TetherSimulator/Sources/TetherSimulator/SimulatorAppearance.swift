import Foundation
import TetherCore

/// CoreDevice's appearance command also accepts the UUID of a booted iOS simulator.
struct SimulatorAppearance: Sendable {
    let guest: SimulatorGuest
    var runProcess: @Sendable (URL, [String], [String: String]?, Duration) async throws -> ProcessOutput = Subprocess.run

    struct Values: Decodable {
        private var textSize: String?
        private var liquidGlassOpacity: Double?
        private var lookAndFeel: String?
        private var supportedLooksAndFeels: [String]?

        var contentSize: ContentSize? {
            guard let textSize else { return nil }
            let name = textSize.lowercased().filter(\.isLetter)
            return ContentSize.allCases.first { $0.rawValue.filter(\.isLetter) == name }
        }

        var liquidGlass: (value: Double, control: LiquidGlassControl)? {
            if let liquidGlassOpacity, (0...1).contains(liquidGlassOpacity) {
                return (liquidGlassOpacity, .opacity)
            }
            let presets = Set(supportedLooksAndFeels?.compactMap(Self.preset) ?? [])
            guard presets == [0, 1], let value = lookAndFeel.flatMap(Self.preset) else { return nil }
            return (value, .clearOrTinted)
        }

        private static func preset(_ name: String) -> Double? {
            switch name.lowercased() {
            case "clear", "clear liquid glass": 0
            case "tinted", "tinted liquid glass": 1
            default: nil
            }
        }
    }

    private struct Response: Decodable {
        let result: Values
    }

    func read() async throws -> Values {
        let output = try await run(["info", "appearance", "--json-output", "-"], operation: "read the appearance settings")
        return try JSONDecoder().decode(Response.self, from: Data(output.standardOutput.utf8)).result
    }

    func setContentSize(_ size: ContentSize) async throws {
        let largerSizes = size.isAccessibilitySize ? ["--larger-accessibility-sizes", "on"] : []
        _ = try await run(["settings", "appearance", "--text-size", size.rawValue] + largerSizes, operation: "set the text size")
    }

    func setLiquidGlass(_ value: Double) async throws {
        guard value.isFinite else { throw DeviceError.operationFailed("Liquid Glass opacity must be a number from 0 to 1.") }
        guard let current = (try await read()).liquidGlass else {
            throw DeviceError.unsupported("changing Liquid Glass on this simulator runtime")
        }
        let target: Double
        let arguments: [String]
        switch current.control {
        case .opacity:
            target = min(max(value, 0), 1)
            arguments = ["--liquid-glass-opacity", String(target)]
        case .clearOrTinted:
            target = value >= 0.5 ? 1 : 0
            arguments = ["--look-and-feel", target == 1 ? "tinted" : "clear"]
        }
        _ = try await run(["settings", "appearance"] + arguments, operation: "change Liquid Glass")
        guard let applied = (try await read()).liquidGlass, abs(applied.value - target) < 0.01 else {
            throw DeviceError.operationFailed("The simulator did not apply the requested Liquid Glass setting.")
        }
    }

    private func run(_ arguments: [String], operation: String) async throws -> ProcessOutput {
        try Task.checkCancellation()
        let output = try await runProcess(
            URL(filePath: "/usr/bin/xcrun"),
            ["devicectl", "device"] + arguments + ["--device", guest.udid, "--quiet", "--timeout", "8"],
            ["DEVELOPER_DIR": guest.simctl.developerDirectory.path], .seconds(10)
        )
        guard output.succeeded else {
            throw DeviceError.operationFailed("Could not \(operation): \(output.failureMessage)")
        }
        return output
    }
}
