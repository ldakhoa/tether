import Foundation
import TetherCore
internal import TetherCoreFFI

final class RollingBufferAdapter: FfiRollingBufferHost {
    private let service: any RollingBufferService

    init(_ service: any RollingBufferService) {
        self.service = service
    }

    func buffer(deviceId: String, action: String, arguments: String) async throws -> FfiBufferResult {
        try await bridging {
            guard let action = RollingBufferRequest.Action(rawValue: action) else {
                throw DeviceError.operationFailed("Unknown rolling frame buffer action.")
            }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            let request = try decoder.decode(RollingBufferRequest.self, from: Data(arguments.utf8))
            let result = try await service.buffer(action, request: request, deviceID: DeviceID(deviceId))
            return FfiBufferResult(json: result.json, jpeg: result.jpeg)
        }
    }
}
