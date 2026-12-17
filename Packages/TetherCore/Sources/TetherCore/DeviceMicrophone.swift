import Foundation

public enum MicrophonePCM {
    public static let rate = 48_000
    public static let frames = rate / 50
    public static let bytes = frames * MemoryLayout<Int16>.size
}

public protocol DeviceMicrophoneProvider: DeviceSession {
    var supportsMicrophone: Bool { get }
    func openMicrophone() async throws -> any DeviceMicrophone
}

public protocol DeviceMicrophone: AnyObject, Sendable {
    func offer(_ pcm16LittleEndian: Data) -> Bool
    func stop()
}
