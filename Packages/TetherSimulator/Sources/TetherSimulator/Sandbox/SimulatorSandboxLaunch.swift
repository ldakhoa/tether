import Foundation
import TetherCore

extension SimulatorSandbox {
    /// SpringBoard can miss the notification for an app installed in the sandbox. Only
    /// retry a launch that FrontBoard explicitly refused before starting the app.
    static func launch(
        _ bundleID: String, sandboxed: Bool, attempt: () async throws -> ProcessOutput,
        installed: () async throws -> Bool, refresh: () async throws -> Void
    ) async throws -> ProcessOutput {
        do {
            return try await attempt()
        } catch let error as DeviceError {
            guard sandboxed, case .operationFailed(let message) = error,
                message.contains("FBSOpenApplicationServiceErrorDomain"),
                message.contains("NotFound"), message.contains("Application \"\(bundleID)\" is unknown to FrontBoard")
            else { throw error }
            try Task.checkCancellation()
            guard try await installed() else { throw error }
            try Task.checkCancellation()
            try await refresh()
            try Task.checkCancellation()
            return try await attempt()
        }
    }
}

extension SimulatorBootState.Record {
    func permitsHomeScreenRefresh(for boot: String?) -> Bool {
        bootTime == boot && sandboxPorts != nil && checkedLauncher != nil
    }
}

extension SimulatorSession {
    func checkSandboxBoot() throws {
        try checkOpen()
        let info = bridgeDevice.info()
        guard info.udid == device.id.rawValue, SimulatorMapping.state(raw: info.state) == .booted,
            SimulatorBackend.bootRecord(info)?.permitsHomeScreenRefresh(for: bootTime) == true
        else { throw SimulatorSandboxFailure.testNotRun }
    }
}
