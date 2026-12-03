import Foundation

/// LookinServer's framing: Peertalk frames. A 16-byte header of four big-endian `UInt32`s
/// (framing version, request type, tag, payload length) and then the payload, a keyed archive.
/// A response carries the type and tag of its request.
struct Frame: Equatable, Sendable {
    static let headerSize = 16
    static let framingVersion: UInt32 = 1
    /// Payloads above this are refused, so a corrupt length cannot exhaust memory.
    static let maximumPayload = 256 * 1024 * 1024

    var type: UInt32
    var tag: UInt32
    var payload: Data

    func encoded() -> Data {
        var data = Data(capacity: Self.headerSize + payload.count)
        for word in [Self.framingVersion, type, tag, UInt32(payload.count)] {
            withUnsafeBytes(of: word.bigEndian) { data.append(contentsOf: $0) }
        }
        data.append(payload)
        return data
    }

    enum ParseError: Error, Equatable {
        case unsupportedFramingVersion(UInt32)
        case payloadTooLarge(Int)
    }

    /// Takes every complete frame off the front of `buffer`.
    static func parse(_ buffer: inout Data) throws -> [Frame] {
        var frames: [Frame] = []
        while buffer.count >= headerSize {
            let start = buffer.startIndex
            func word(_ index: Int) -> UInt32 {
                let base = start + index * 4
                return buffer[base..<(base + 4)].reduce(0) { $0 << 8 | UInt32($1) }
            }
            guard word(0) == framingVersion else { throw ParseError.unsupportedFramingVersion(word(0)) }
            let length = Int(word(3))
            guard length <= maximumPayload else { throw ParseError.payloadTooLarge(length) }
            guard buffer.count >= headerSize + length else { break }
            let body = (start + headerSize)..<(start + headerSize + length)
            frames.append(Frame(type: word(1), tag: word(2), payload: Data(buffer[body])))
            buffer.removeSubrange(start..<body.upperBound)
        }
        if buffer.isEmpty { buffer = Data() }
        return frames
    }
}

/// Facts about the LookinServer protocol that Tether relies on.
public enum LookinProtocol {
    /// Connection protocol versions this client understands (`LookinConnectionResponseAttachment
    /// .lookinServerVersion`). LookinServer 1.2.x reports 7.
    public static let supportedVersions: ClosedRange<Int> = 7...7
    /// Simulator apps listen on the Mac's loopback, on the first free port of these.
    public static let simulatorPorts: ClosedRange<UInt16> = 47164...47169
    /// Apps on a physical device listen on the device, on the first free port of these; reach
    /// them through a usbmuxd port forward.
    public static let devicePorts: ClosedRange<UInt16> = 47175...47179
    /// Sent as the client version: servers send custom attributes to clients from 1.0.4 on.
    static let clientReadableVersion = "1.0.7"

    enum RequestType: UInt32 {
        case ping = 200
        case app = 201
        case hierarchy = 202
        case inbuiltAttributeModification = 204
        case attributeModificationPatch = 205
        case invokeMethod = 206
        case allAttributeGroups = 210
    }

    /// `LookinStaticAsyncUpdateTaskType`.
    enum ScreenshotTask: Int {
        case solo = 1
        case group = 2
    }

    /// Error codes in LookinServer's `LookinError` domain.
    enum ErrorCode {
        static let objectNotFound = -500
        static let modifyValueTypeInvalid = -501
        static let exception = -502
        static let serverVersionTooHigh = -600
        static let serverVersionTooLow = -601
    }
}
