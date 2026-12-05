import Foundation

/// One message on the probe's socket (PROTOCOL.md, "Frames"):
///
///     u32 body length N (big-endian), counting everything after this field
///     u32 JSON length J (big-endian), J <= N - 4
///     J bytes of UTF-8 JSON (an object)
///     N - 4 - J bytes of attachment (PNG for images; empty otherwise)
struct ProbeFrame: Sendable, Equatable {
    var json: Data
    var attachment: Data

    init(json: Data, attachment: Data = Data()) {
        self.json = json
        self.attachment = attachment
    }

    func encoded() -> Data {
        var data = Data(capacity: 8 + json.count + attachment.count)
        func append(_ value: UInt32) { withUnsafeBytes(of: value.bigEndian) { data.append(contentsOf: $0) } }
        append(UInt32(4 + json.count + attachment.count))
        append(UInt32(json.count))
        data.append(json)
        data.append(attachment)
        return data
    }
}

enum ProbeFrameError: Error, Equatable {
    /// The body length is over the reader's limit.
    case tooLarge(Int, limit: Int)
    /// The body is shorter than its JSON length field.
    case tooShort
    /// The JSON length is longer than the body.
    case jsonLengthOutOfRange
}

/// Collects bytes as they arrive and cuts them into frames; a frame may arrive in any number of
/// pieces, and one read may hold several frames.
struct ProbeFrameReader: Sendable {
    let maximumBodyLength: Int
    private var buffer = Data()

    init(maximumBodyLength: Int) {
        self.maximumBodyLength = maximumBodyLength
    }

    mutating func append(_ data: Data) {
        buffer.append(data)
    }

    /// Bytes received but not yet part of a whole frame.
    var pendingByteCount: Int { buffer.count }

    /// The next whole frame, nil when more bytes are needed. Throws when the stream is broken;
    /// the connection must then be closed.
    mutating func next() throws -> ProbeFrame? {
        guard buffer.count >= 4 else { return nil }
        let start = buffer.startIndex
        let length = Int(Self.uint32(buffer, at: start))
        if length > maximumBodyLength { throw ProbeFrameError.tooLarge(length, limit: maximumBodyLength) }
        if length < 4 { throw ProbeFrameError.tooShort }
        guard buffer.count >= 4 + length else { return nil }
        let jsonLength = Int(Self.uint32(buffer, at: start + 4))
        if jsonLength > length - 4 { throw ProbeFrameError.jsonLengthOutOfRange }
        let jsonStart = start + 8
        let json = Data(buffer[jsonStart..<jsonStart + jsonLength])
        let attachment = Data(buffer[jsonStart + jsonLength..<start + 4 + length])
        buffer = Data(buffer[(start + 4 + length)...])
        return ProbeFrame(json: json, attachment: attachment)
    }

    private static func uint32(_ data: Data, at index: Data.Index) -> UInt32 {
        data[index..<index + 4].reduce(0) { $0 << 8 | UInt32($1) }
    }
}
