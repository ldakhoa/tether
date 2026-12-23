import CoreDeviceUtilities
import Foundation

public class DeviceManager {
    public static var shared: DeviceManager { fatalError() }
    public var devices: [UUID: RemoteDevice] { fatalError() }
    public func awaitFullInitialization() async { fatalError() }
}

public struct ProcessToken {}

public enum CodableValue {
    case int(Int)
    public init?(_ value: Any) { fatalError() }
}

public struct DeviceMediaStream {
    public enum Direction { case output }
    public enum StreamType { case video }
    public struct DeviceServerInfo {
        public var running: Bool { fatalError() }
        public var sessions: [SessionInfo]? { fatalError() }
    }
    public struct SessionInfo {
        public var connection: ConnectionInfo? { fatalError() }
    }
    public struct StartRequest {
        public init(timeout: UInt, type: StreamType, direction: Direction, negotiatorOffer: Data,
                    clientSupportedFeatures: UInt64, receiverIP: String?, receiverPort: UInt16?,
                    options: [String: CodableValue]) { fatalError() }
    }
    public struct StopRequest {
        public init(stopAll: Bool, identifiers: [UInt32]?) { fatalError() }
    }
    public struct StopResponse {
        public var stoppedStreams: [UInt32]? { fatalError() }
    }
    public struct StartResponse {
        public var connection: ConnectionInfo { fatalError() }
        public var negotiatorAnswer: Data { fatalError() }
    }
    public struct ConnectionInfo { public var streamConfig: MediaStreamConfig { fatalError() } }
    public struct MediaStreamConfig {
        public var SourcePort: UInt16 { fatalError() }
        public var DestPort: UInt16 { fatalError() }
        public var LocalSSRC: UInt32 { fatalError() }
        public var RemoteSSRC: UInt32 { fatalError() }
        public var PixelFormat: UInt32 { fatalError() }
        public var VideoStreamMode: Int { fatalError() }
        public var VideoResolution: Int { fatalError() }
        public var AccessNetworkType: Int { fatalError() }
        public var TransportProtocolType: Int { fatalError() }
        public var TilesPerFrame: UInt { fatalError() }
        public var RXMinBitrate: UInt { fatalError() }
        public var RXMaxBitrate: UInt { fatalError() }
        public var TXMinBitrate: UInt { fatalError() }
        public var TXMaxBitrate: UInt { fatalError() }
        public var Framerate: UInt { fatalError() }
        public var CustomWidth: UInt { fatalError() }
        public var CustomHeight: UInt { fatalError() }
        public var DisplayID: UInt { fatalError() }
        public var KeyFrameInterval: UInt { fatalError() }
        public var RecommendedMTU: UInt { fatalError() }
        public var HDRMode: UInt { fatalError() }
        public var RxCodecFeatureListString: String { fatalError() }
        public var TxCodecFeatureListString: String { fatalError() }
        public var RTCPSendInterval: Double { fatalError() }
        public var RTCPTimeoutInterval: Double { fatalError() }
        public var RTCPTimeoutEnabled: Bool { fatalError() }
        public var RateAdaptationEnabled: Bool { fatalError() }
        public var IsltrpEnabled: Bool { fatalError() }
    }
    public struct SupportInfo {
        public var supportedFeatures: UInt64 { fatalError() }
        public var supportedFeaturesDescription: String { fatalError() }
        public var avcFrameworkVersion: String? { fatalError() }
        public var coreDeviceVersion: String? { fatalError() }
    }
    public struct SupportInfoResponse {
        public var device: SupportInfo { fatalError() }
        public var client: SupportInfo { fatalError() }
    }
}

extension RemoteDevice {
    public var mediaStreamServerStatus: DeviceMediaStream.DeviceServerInfo { get async throws { fatalError() } }
    public var mediaStreamSupportInfo: DeviceMediaStream.SupportInfoResponse { get async throws { fatalError() } }
    public func startMediaStream(with request: DeviceMediaStream.StartRequest) async throws -> DeviceMediaStream.StartResponse { fatalError() }
    public func stopMediaStream(with request: DeviceMediaStream.StopRequest) async throws -> DeviceMediaStream.StopResponse { fatalError() }
}

public class RemoteDevice {
    public func viewScreen() async throws -> ProcessToken { fatalError() }

    public func getImplementation<Feature: DeviceCapability>(for member: CapabilityStaticMember<Feature>) async throws -> Feature.ProtocolType {
        fatalError()
    }
}

public protocol DeviceCapability { associatedtype ProtocolType }
public protocol DeviceCapabilityProtocol {}
public struct CoreDeviceError: Error {}
public protocol CaptureScreenshotProtocol: DeviceCapabilityProtocol {}

extension CaptureScreenshotProtocol {
    public func captureScreenshot(displayUniqueID: String?) async throws(CoreDeviceError) -> CaptureScreenshotOutput { fatalError() }
}

public struct CaptureScreenshotCapability: DeviceCapability {
    public typealias ProtocolType = any CaptureScreenshotProtocol
}

public struct CapabilityStaticMember<Feature> {}

extension CapabilityStaticMember where Feature: DeviceCapability {
    public static var captureScreenshot: CapabilityStaticMember<CaptureScreenshotCapability> { fatalError() }
}
