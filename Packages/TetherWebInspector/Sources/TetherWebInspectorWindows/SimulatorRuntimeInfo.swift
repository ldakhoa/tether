import Foundation

/// The OS version and build a simulator runs, for `debuggableInfo`: read from `simctl` once per
/// simulator. Nil fields when it cannot be read; the front end then says "Unknown".
public enum SimulatorRuntimeInfo {
    public struct Runtime: Equatable, Sendable {
        public var version: String?
        public var build: String?
    }

    /// Runs `xcrun simctl list -j devices runtimes`.
    public static func runtime(of udid: String) async -> Runtime {
        let output = await Task.detached { () -> Data? in
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/xcrun")
            process.arguments = ["simctl", "list", "-j", "devices", "runtimes"]
            let pipe = Pipe()
            process.standardOutput = pipe
            process.standardError = FileHandle.nullDevice
            do { try process.run() } catch { return nil }
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return process.terminationStatus == 0 ? data : nil
        }.value
        guard let output else { return Runtime() }
        return runtime(of: udid, in: output)
    }

    /// The runtime of `udid` in `simctl list -j devices runtimes` output.
    static func runtime(of udid: String, in json: Data) -> Runtime {
        guard let root = try? JSONSerialization.jsonObject(with: json) as? [String: Any],
            let devices = root["devices"] as? [String: [[String: Any]]]
        else { return Runtime() }
        guard let runtimeID = devices.first(where: { $0.value.contains { $0["udid"] as? String == udid } })?.key
        else { return Runtime() }
        let runtimes = root["runtimes"] as? [[String: Any]] ?? []
        if let runtime = runtimes.first(where: { $0["identifier"] as? String == runtimeID }) {
            return Runtime(version: runtime["version"] as? String, build: runtime["buildversion"] as? String)
        }
        // com.apple.CoreSimulator.SimRuntime.iOS-27-0 → 27.0
        let tail = runtimeID.split(separator: ".").last.map(String.init) ?? ""
        let numbers = tail.split(separator: "-").dropFirst().joined(separator: ".")
        return Runtime(version: numbers.isEmpty ? nil : numbers, build: nil)
    }
}
