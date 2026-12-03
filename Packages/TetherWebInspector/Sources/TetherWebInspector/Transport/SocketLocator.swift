import Foundation

/// Finds the Unix socket a device's web inspector service listens on.
public protocol WebInspectorSocketLocator: Sendable {
    func socketPath(for device: WebInspectorDevice) async throws -> String
}

/// The default locator. Each booted simulator runs its own `webinspectord_sim`, whose socket lives
/// in the simulator's private launchd directory under `/private/tmp`; the simulator's launchd
/// publishes the path in its environment as `RWI_LISTEN_SOCKET` (Safari on the Mac reads the same
/// variable). `simctl getenv` reads it without touching the device.
public struct SimulatorSocketLocator: WebInspectorSocketLocator {
    public static let environmentKey = "RWI_LISTEN_SOCKET"

    public init() {}

    public func socketPath(for device: WebInspectorDevice) async throws -> String {
        let result = try await Self.run("/usr/bin/xcrun", ["simctl", "getenv", device.udid, Self.environmentKey])
        let path = result.output.trimmingCharacters(in: .whitespacesAndNewlines)
        guard result.status == 0, !path.isEmpty else {
            let detail = result.error.trimmingCharacters(in: .whitespacesAndNewlines)
            if detail.localizedCaseInsensitiveContains("not booted") || detail.contains("Shutdown") {
                throw WebInspectorError.serviceUnavailable("simulator \(device.udid) is not booted.")
            }
            throw WebInspectorError.serviceUnavailable(
                detail.isEmpty ? "simulator \(device.udid) publishes no \(Self.environmentKey)." : detail)
        }
        guard FileManager.default.fileExists(atPath: path) else {
            throw WebInspectorError.serviceUnavailable("the socket \(path) of simulator \(device.udid) does not exist.")
        }
        return path
    }

    struct Output: Sendable {
        var status: Int32
        var output: String
        var error: String
    }

    static func run(_ executable: String, _ arguments: [String]) async throws -> Output {
        try await withCheckedThrowingContinuation { continuation in
            let process = Process()
            process.executableURL = URL(fileURLWithPath: executable)
            process.arguments = arguments
            let output = Pipe()
            let error = Pipe()
            process.standardOutput = output
            process.standardError = error
            process.standardInput = FileHandle.nullDevice
            process.terminationHandler = { process in
                let out = output.fileHandleForReading.readDataToEndOfFile()
                let err = error.fileHandleForReading.readDataToEndOfFile()
                continuation.resume(
                    returning: Output(
                        status: process.terminationStatus, output: String(decoding: out, as: UTF8.self),
                        error: String(decoding: err, as: UTF8.self)))
            }
            do {
                try process.run()
            } catch {
                continuation.resume(throwing: error)
            }
        }
    }
}

/// A fixed socket path, for tests and for a service found some other way.
public struct FixedSocketLocator: WebInspectorSocketLocator {
    public var path: String

    public init(path: String) {
        self.path = path
    }

    public func socketPath(for device: WebInspectorDevice) async throws -> String { path }
}
