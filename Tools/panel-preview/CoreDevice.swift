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
    public struct DeviceServerInfo { public var running: Bool { fatalError() } }
    public struct StartRequest {
        public init(timeout: UInt, type: StreamType, direction: Direction, negotiatorOffer: Data,
                    clientSupportedFeatures: UInt64, receiverIP: String?, receiverPort: UInt16?,
                    options: [String: CodableValue]) { fatalError() }
    }
    public struct StopRequest {
        public init(stopAll: Bool, identifiers: [UInt32]?) { fatalError() }
    }
    public struct StopResponse {}
    public struct StartResponse { public var connection: ConnectionInfo { fatalError() } }
    public struct ConnectionInfo { public var streamConfig: MediaStreamConfig { fatalError() } }
    public struct MediaStreamConfig {
        public var SourcePort: UInt16 { fatalError() }
        public var LocalSSRC: UInt32 { fatalError() }
        public var RemoteSSRC: UInt32 { fatalError() }
    }
}

extension RemoteDevice {
    public var mediaStreamServerStatus: DeviceMediaStream.DeviceServerInfo { get async throws { fatalError() } }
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
