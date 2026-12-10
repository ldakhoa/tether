import Foundation
import TetherCore
internal import TetherCoreFFI

extension SessionAdapter {
    func listAppPermissions(bundleId: String?) async throws -> String {
        guard let actions = session as? any AppActionsSession else {
            throw FfiDeviceError.Unsupported(operation: "listing permissions")
        }
        return try await bridging {
            let snapshot = try await actions.listPermissions(for: bundleId)
            let encoder = JSONEncoder()
            encoder.keyEncodingStrategy = .convertToSnakeCase
            return String(decoding: try encoder.encode(snapshot), as: UTF8.self)
        }
    }

    func setCaDebug(option: String, enabled: Bool) async throws {
        guard let option = CADebugOption(rawValue: option) else {
            throw FfiDeviceError.OperationFailed(message: "Unknown Core Animation debug option.")
        }
        try await bridging { try await session.setCADebugOption(option, enabled: enabled) }
    }

    func simulateMemoryWarning() async throws {
        try await bridging { try await session.simulateMemoryWarning() }
    }

    func sendEmulatorEvent(event: FfiEmulatorEvent) async throws {
        try await bridging { try await session.send(EmulatorEvent(event)) }
    }

    func addMedia(paths: [String]) async throws {
        let urls = paths.map { URL(filePath: $0) }
        try await bridging { try await session.addMedia(urls) }
    }
}
