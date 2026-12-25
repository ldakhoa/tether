import Foundation
import TetherCore

/// Runs `xcrun devicectl` and reads its `--json-output` file. Human-readable output is never
/// parsed; it is only shown to the user when a command fails without writing JSON.
struct DeviceCtl: Sendable {
    /// Extra environment, e.g. `DEVELOPER_DIR`.
    var environment: [String: String] = [:]
    var streamsDisplayChanges = false
    /// Where the watch on a device's displays is on record: it runs until it is told to stop.
    var children: ChildProcesses = .shared
    var panelPreview: URL?
    /// Starts a process and waits for it. Tests replace it to see the arguments `xcrun` is given
    /// without running anything.
    var runner: Runner = DeviceCtl.runProcess

    typealias Runner = @Sendable (_ executable: URL, _ arguments: [String], _ environment: [String: String], _ timeout: Duration) async throws -> ProcessOutput

    static let runProcess: Runner = { executable, arguments, environment, timeout in
        try await Subprocess.run(executable, arguments: arguments, environment: environment, timeout: timeout)
    }

    func displayChanges(deviceID: String) -> AsyncStream<Void> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            guard streamsDisplayChanges else { continuation.finish(); return }
            let child = ChildProcess(Subprocess.xcrun, arguments: ["devicectl", "device", "info", "displays", "--device", deviceID, "--stream"],
                environment: environment, outputLimit: 0, registry: children) { _ in continuation.yield(()) }
            do { try child.start() } catch { continuation.finish(); return }
            let task = Task {
                _ = await child.waitForExit()
                continuation.finish()
            }
            continuation.onTermination = { _ in
                task.cancel()
                Task { await child.stop() }
            }
        }
    }

    /// Runs `devicectl <arguments>` and decodes the `result` object.
    ///
    /// - Parameters:
    ///   - operation: What is being attempted, in words that finish "Could not …", e.g.
    ///     "take a screenshot". Used in error messages.
    ///   - deviceName: Named in error messages so the user knows which device to look at.
    func run<Result: Decodable>(
        _ arguments: [String],
        as type: Result.Type,
        operation: String,
        deviceName: String? = nil,
        timeout: Duration = .seconds(60)
    ) async throws -> Result {
        let output = try await runEnvelope(arguments, as: type, operation: operation, deviceName: deviceName, timeout: timeout)
        guard let result = output else {
            throw DeviceError.operationFailed("Could not \(operation): devicectl returned no result.")
        }
        return result
    }

    /// Like `run`, for commands whose result does not matter.
    func check(_ arguments: [String], operation: String, deviceName: String? = nil, timeout: Duration = .seconds(60)) async throws {
        _ = try await runEnvelope(arguments, as: IgnoredResult.self, operation: operation, deviceName: deviceName, timeout: timeout)
    }

    /// Like `check`, but returns false when CoreDevice does not know the device: it is not in its
    /// list, or left it while the command ran.
    func checkKnown(_ arguments: [String], operation: String, deviceName: String? = nil, timeout: Duration = .seconds(60)) async throws -> Bool {
        do {
            _ = try await runEnvelopeAndOutput(
                arguments, as: IgnoredResult.self, operation: operation, deviceName: deviceName, timeout: timeout, reportsUnknownDevice: true)
            return true
        } catch is UnknownDevice {
            return false
        }
    }

    private struct UnknownDevice: Error {}

    /// Like `check`, for a command whose payload is what it prints on standard output (such as
    /// `device pasteboard paste`); `--quiet` keeps devicectl's own messages out of it.
    func standardOutput(_ arguments: [String], operation: String, deviceName: String? = nil, timeout: Duration = .seconds(60)) async throws -> Data {
        try await runEnvelopeAndOutput(arguments, as: IgnoredResult.self, operation: operation, deviceName: deviceName, timeout: timeout).1.standardOutput
    }

    private func runEnvelope<Result: Decodable>(
        _ arguments: [String],
        as type: Result.Type,
        operation: String,
        deviceName: String?,
        timeout: Duration
    ) async throws -> Result? {
        try await runEnvelopeAndOutput(arguments, as: type, operation: operation, deviceName: deviceName, timeout: timeout).0
    }

    private func runEnvelopeAndOutput<Result: Decodable>(
        _ arguments: [String],
        as type: Result.Type,
        operation: String,
        deviceName: String?,
        timeout: Duration,
        reportsUnknownDevice: Bool = false
    ) async throws -> (Result?, ProcessOutput) {
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-physical", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let jsonURL = directory.appending(path: "devicectl-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: jsonURL) }

        let seconds = max(1, Int(timeout.components.seconds))
        let fullArguments = ["devicectl"] + arguments + ["--json-output", jsonURL.path, "--quiet", "--timeout", String(seconds)]
        let output = try await runner(Subprocess.xcrun, fullArguments, environment, timeout + .seconds(15))

        guard let data = try? Data(contentsOf: jsonURL), !data.isEmpty else {
            throw Self.failureWithoutJSON(output, operation: operation)
        }
        let envelope: DeviceCtlEnvelope<Result>
        do {
            envelope = try JSONDecoder().decode(DeviceCtlEnvelope<Result>.self, from: data)
        } catch {
            throw DeviceError.operationFailed("Could not \(operation): devicectl wrote output Tether does not understand (\(error.localizedDescription)).")
        }
        if let error = envelope.error {
            if reportsUnknownDevice, error.isUnknownDevice { throw UnknownDevice() }
            throw DeviceCtlErrors.map(error, outcome: envelope.info?.outcome, operation: operation, deviceName: deviceName)
        }
        if let outcome = envelope.info?.outcome, outcome != "success" {
            throw DeviceError.operationFailed("Could not \(operation): devicectl reported \"\(outcome)\".")
        }
        return (envelope.result, output)
    }

    static func failureWithoutJSON(_ output: ProcessOutput, operation: String) -> DeviceError {
        let message = output.failureMessage
        // xcrun exits 72 when it cannot find the tool.
        if output.status == 72 || message.contains("unable to find utility") {
            return .backendUnavailable(DeviceCtlErrors.xcodeMissing)
        }
        return .operationFailed("Could not \(operation): \(message)")
    }
}

/// Turns devicectl's errors into `DeviceError`s that say what to do.
enum DeviceCtlErrors {
    static let xcodeMissing =
        "Physical devices need Xcode 15 or later. Install Xcode from the App Store, open it once, then run `sudo xcode-select -s /Applications/Xcode.app`."

    static func map(_ error: DeviceCtlErrorPayload, outcome: String?, operation: String, deviceName: String?) -> DeviceError {
        let device = deviceName ?? "The device"
        let chain = error.descriptionChain
        let text = chain.joined(separator: " ")
        let lowered = text.lowercased()

        if outcome == "cancelled" {
            return .operationFailed("Could not \(operation): it was cancelled.")
        }
        // "The capability “X” is not supported by this device."
        if error.domain == "com.apple.dt.CoreDeviceError" && error.code == 1001 {
            let capability = error.userInfo?["CapabilityName"]?.stringValue
            return .unsupported(capability.map { "\(operation) (\($0))" } ?? operation)
        }
        if lowered.contains("developer mode") {
            return .operationFailed(
                "Could not \(operation): Developer Mode is off on \(device). Turn it on in Settings › Privacy & Security › Developer Mode, restart the device, then confirm when it asks."
            )
        }
        if lowered.contains("untrusted developer") || lowered.contains("not been explicitly trusted") || lowered.contains("invalid code signature") {
            return .operationFailed(
                "Could not \(operation): \(device) does not trust this app's developer yet. On the device, open Settings › General › VPN & Device Management, choose the developer and tap Trust."
            )
        }
        if lowered.contains("passcode") || lowered.contains("is locked") || lowered.contains("device locked") || lowered.contains("unlock") {
            return .operationFailed("Could not \(operation): \(device) is locked. Unlock it and try again.")
        }
        if lowered.contains("not paired") || lowered.contains("pairing") || lowered.contains("trust") {
            return .operationFailed(
                "Could not \(operation): \(device) does not trust this Mac. Connect it with a cable, unlock it and tap Trust, then try again."
            )
        }
        if lowered.contains("developer disk image") || lowered.contains("ddi") {
            return .operationFailed(
                "Could not \(operation): the developer disk image could not be mounted on \(device). Unlock it, keep it connected, and open Window › Devices and Simulators in Xcode once."
            )
        }
        if lowered.contains("timed out") || lowered.contains("timeout") {
            return .timedOut(operation)
        }
        if error.code == 4000 || lowered.contains("disconnected") || lowered.contains("not connected") || lowered.contains("unavailable") {
            return .operationFailed(
                "Could not \(operation): \(device) is not reachable. Check the cable, or that it is awake and on the same network as this Mac, then try again. (\(text))"
            )
        }
        let detail = text.isEmpty ? "\(error.domain) error \(error.code)" : text
        return .operationFailed("Could not \(operation): \(detail)")
    }
}
