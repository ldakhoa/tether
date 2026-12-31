import Foundation
import TetherCore
internal import TetherCoreFFI

/// A `NetworkCaptureService` that picks a device's requests where they are recorded, so a tool's
/// question about a long history copies only what the answer shows. Any other service answers
/// from `requests(for:)`.
protocol NetworkRequestSelecting: NetworkCaptureService {
    func selectRequests(for deviceID: DeviceID, query: FfiNetworkQuery) async -> FfiNetworkSelection
}

/// A `NetworkCaptureService` (normally the app's shared `ProxyNetworkCaptureService`) as the
/// core's network host, for the `network_*` tools. The registry gives `startCapture` the
/// device's session, which decides whether the device is routed automatically.
final class NetworkAdapter: FfiNetworkHost {
    private let service: any NetworkCaptureService
    private let registry: DeviceRegistry

    init(_ service: any NetworkCaptureService, registry: DeviceRegistry) {
        self.service = service
        self.registry = registry
    }

    func status(deviceId: String) async throws -> FfiNetworkCaptureStatus {
        try await network { FfiNetworkCaptureStatus(await service.status(for: DeviceID(deviceId))) }
    }

    func startCapture(deviceId: String) async throws -> FfiNetworkCaptureStart {
        try await network {
            let session = try await registry.session(for: DeviceID(deviceId))
            let result = try await service.startCaptureReporting(on: session)
            return FfiNetworkCaptureStart(status: FfiNetworkCaptureStatus(result.status), started: result.started)
        }
    }

    func stopCapture(deviceId: String) async throws {
        try await network { try await service.stopCapture(deviceID: DeviceID(deviceId)) }
    }

    func requests(deviceId: String) async throws -> [FfiNetworkRequest] {
        try await network { await service.requests(for: DeviceID(deviceId)).map(FfiNetworkRequest.init) }
    }

    func selectRequests(deviceId: String, query: FfiNetworkQuery) async throws -> FfiNetworkSelection? {
        guard let service = service as? any NetworkRequestSelecting else { return nil }
        return await service.selectRequests(for: DeviceID(deviceId), query: query)
    }

    func body(requestId: UInt64, part: FfiNetworkBodyPart) async throws -> FfiNetworkBody? {
        try await network {
            let part: NetworkBodyPart =
                switch part {
                case .request: .request
                case .response: .response
                }
            return try await service.body(part, of: requestId).map {
                FfiNetworkBody(data: $0.data, isTruncated: $0.isTruncated, contentType: $0.contentType)
            }
        }
    }

    func clear(deviceId: String) async throws {
        await service.clear(deviceID: DeviceID(deviceId))
    }

    func exportHar(deviceId: String, requestIds: [UInt64]?, file: String) async throws -> UInt64 {
        try await network {
            do {
                return UInt64(
                    try await service.exportHAR(
                        deviceID: DeviceID(deviceId), requestIDs: requestIds, to: URL(filePath: file)))
            } catch let error as POSIXError {
                throw FfiNetworkHostError.NotWritten(code: error.code.rawValue)
            }
        }
    }

    func curlCommand(requestId: UInt64) async throws -> String {
        try await network { try await service.curlCommand(for: requestId) }
    }

    func setConditions(deviceId: String, conditions: FfiNetworkConditions?) async throws -> FfiNetworkCaptureStatus {
        try await network {
            FfiNetworkCaptureStatus(
                try await service.setConditions(conditions.map(NetworkConditions.init), for: DeviceID(deviceId)))
        }
    }

    func setConditionsOnCapture(
        deviceId: String, captureId: UInt64, conditions: FfiNetworkConditions?
    ) async throws -> FfiNetworkCaptureStatus {
        try await network {
            FfiNetworkCaptureStatus(
                try await service.setConditions(
                    conditions.map(NetworkConditions.init), for: DeviceID(deviceId), captureID: captureId))
        }
    }
}

/// Runs a service call, turning what it throws into the error the core understands.
private func network<T>(_ body: () async throws -> T) async throws -> T {
    do {
        return try await body()
    } catch is CancellationError {
        throw FfiNetworkHostError.Cancelled
    } catch let error as FfiNetworkHostError {
        throw error
    } catch let error as DeviceError {
        let message = error.localizedDescription
        switch error {
        case .unsupported, .backendUnavailable: throw FfiNetworkHostError.Unsupported(message: message)
        case .deviceNotFound: throw FfiNetworkHostError.NotFound(message: message)
        case .ambiguousDevice, .noDeviceSelected, .notBooted, .timedOut, .operationFailed:
            throw FfiNetworkHostError.Failed(message: message)
        }
    } catch {
        throw FfiNetworkHostError.Failed(message: error.localizedDescription)
    }
}

// MARK: Conversions

extension FfiNetworkCaptureStatus {
    fileprivate init(_ s: NetworkCaptureStatus) {
        let trust: FfiNetworkCertificateTrust =
            switch s.certificateTrust {
            case .unknown: .unknown
            case .trusted: .trusted
            case .rejected: .rejected
            }
        self.init(
            deviceId: s.deviceID.rawValue, isCapturing: s.isCapturing, routeResetPending: s.routeResetPending,
            captureId: s.captureID, routing: s.routing == .automatic ? .automatic : .manual, proxyHost: s.proxyHost,
            proxyPort: s.proxyPort.map { UInt16(clamping: $0) },
            proxyCredentials: s.proxyCredentials.map { FfiNetworkProxyCredentials(user: $0.user, password: $0.password) },
            certificateDownloadUrl: s.certificateDownloadURL?.absoluteString,
            hasSeenTraffic: s.hasSeenTraffic, hasDownloadedCertificate: s.hasDownloadedCertificate,
            certificateTrust: trust, conditions: s.conditions.map(FfiNetworkConditions.init),
            certificateStep: s.certificateStep)
    }
}

extension FfiNetworkRequest {
    fileprivate init(_ r: NetworkRequest) {
        let kind: FfiNetworkRequestKind =
            switch r.kind {
            case .http: .http
            case .webSocket: .webSocket
            case .tunnel: .tunnel
            }
        let state: FfiNetworkRequestState =
            switch r.state {
            case .pending: .pending
            case .receiving: .receiving
            case .completed: .completed
            case .failed(let reason): .failed(reason: reason)
            }
        self.init(
            id: r.id, deviceId: r.deviceID.rawValue, kind: kind, state: state, method: r.method, url: r.url,
            host: r.host, httpVersion: r.httpVersion,
            requestHeaders: r.requestHeaders.map { FfiNetworkHeader(name: $0.name, value: $0.value) },
            requestBodySize: UInt64(clamping: r.requestBodySize), status: r.status.map { UInt16(clamping: $0) },
            responseHeaders: r.responseHeaders.map { FfiNetworkHeader(name: $0.name, value: $0.value) },
            responseBodySize: UInt64(clamping: r.responseBodySize), startedAt: r.startedAt,
            respondedAt: r.respondedAt, finishedAt: r.finishedAt, conditions: r.conditions)
    }
}
